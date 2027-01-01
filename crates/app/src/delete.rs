//! Deleting files and folders from the app: confirmation dialog, background worker, tree update.

#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui::{self, Color32, Id, Key, RichText};
use spacetree_core::stats::human_size;
use spacetree_core::{NodeId, ROOT, Tree};

use crate::{App, ToastKind, theme, winint};

fn deletion_status(metadata: std::io::Result<std::fs::Metadata>, result: Result<(), String>) -> Result<(), String> {
    match metadata {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(match result {
            Err(original) => format!("{original}; проверка удаления: {e}"),
            Ok(()) => format!("не удалось проверить удаление: {e}"),
        }),
        Ok(_) => Err(result
            .err()
            .unwrap_or_else(|| "удалено не полностью (файлы заняты?)".into())),
    }
}

/// Folders under the volume root whose contents belong to Windows or installed programs.
const SYSTEM_DIRS: &[&str] = &["windows", "program files", "program files (x86)", "programdata"];

pub struct Pending {
    pub ids: Vec<NodeId>,
    pub permanent: bool,
    /// Empty the recycle bin instead of deleting nodes (the ids are the `$Recycle.Bin` folders).
    pub empty_bin: bool,
    /// Replace the duplicates by hard links to the copy that is kept instead of deleting them.
    pub link: bool,
    pub size: u64,
    pub system: bool,
    /// `App::scans` when the ids were taken: they are only valid for that tree.
    pub scan: u64,
}

pub struct Running {
    rx: Receiver<Outcome>,
    /// Progress in bytes (plus a fixed cost per file, so piles of empty files still move the bar).
    done: Arc<AtomicU64>,
    total: u64,
    current: Arc<Mutex<String>>,
    started: Instant,
}

struct Outcome {
    /// `App::scans` of the tree the node ids belong to.
    scan: u64,
    /// Nodes that are gone from disk.
    removed: Vec<NodeId>,
    /// Duplicates that now share the data of the kept copy.
    linked: Vec<NodeId>,
    failed: Vec<(String, String)>,
    recycled: bool,
    free_before: Option<u64>,
    free_after: Option<u64>,
}

fn space_change(before: Option<u64>, after: Option<u64>) -> String {
    match (before, after) {
        (Some(before), Some(after)) => {
            let sign = if after < before { "−" } else { "+" };
            format!(
                "изменение свободного места: {sign}{}",
                human_size(after.abs_diff(before))
            )
        }
        _ => "измерение свободного места недоступно".into(),
    }
}

fn removal_summary(recycled: bool, count: usize, size: u64) -> String {
    if recycled {
        format!(
            "Перемещено в корзину: {count} · размер {}. Снимки и общие блоки могут сохранить данные после очистки корзины",
            human_size(size)
        )
    } else {
        format!("Удалено объектов: {count} · размер {}", human_size(size))
    }
}

#[derive(Default)]
pub struct DeleteState {
    pub pending: Option<Pending>,
    pub running: Option<Running>,
    /// Finished results waiting until the tree can be modified (a CSV export may still read it).
    waiting: Option<Outcome>,
}

impl DeleteState {
    pub fn idle(&self) -> bool {
        self.pending.is_none() && self.running.is_none()
    }

    /// A new tree was installed: a confirmation still on screen refers to nodes of the old one.
    pub fn tree_replaced(&mut self) {
        self.pending = None;
    }

    /// The finished outcome, unless the tree it refers to has been replaced since (`Err`: report it, but do
    /// not touch the current tree — its node ids mean other files).
    fn take_waiting(&mut self, current_scan: u64) -> Option<Result<Outcome, Outcome>> {
        let o = self.waiting.take()?;
        Some(if o.scan == current_scan { Ok(o) } else { Err(o) })
    }
}

/// Progress weight of a subtree: its bytes plus a flat cost per file.
fn weight(size: u64, files: u32) -> u64 {
    size + u64::from(files.max(1)) * FILE_COST
}

const FILE_COST: u64 = 4096;

fn remove_file_progress(p: &Path, done: &AtomicU64) -> Result<(), String> {
    let size = std::fs::symlink_metadata(p).map(|m| m.len()).unwrap_or(0);
    let r = std::fs::remove_file(p).map_err(|e| e.to_string());
    if r.is_ok() {
        done.fetch_add(size + FILE_COST, Relaxed);
    }
    r
}

#[cfg(windows)]
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Junctions, directory symlinks, mount points and cloud placeholders: entries whose contents are not stored in
/// this directory. They are removed as a single entry and never entered, or an elevated delete would wipe whatever
/// the link points at (`%TEMP%\x -> C:\Windows\System32`).
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    { meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 }
    #[cfg(not(windows))]
    { meta.file_type().is_symlink() }
}

/// Removes the link itself. A directory link needs RemoveDirectoryW (`remove_dir`), which never looks inside it.
fn remove_link_progress(p: &Path, meta: &std::fs::Metadata, done: &AtomicU64) -> Result<(), String> {
    #[cfg(windows)]
    let directory = meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0;
    #[cfg(not(windows))]
    let directory = meta.is_dir();
    if directory {
        let r = std::fs::remove_dir(p).map_err(|e| e.to_string());
        if r.is_ok() {
            done.fetch_add(FILE_COST, Relaxed);
        }
        r
    } else {
        remove_file_progress(p, done)
    }
}

/// Removes one entry of any kind without following links. `meta` must come from `symlink_metadata` (or a
/// `DirEntry`), not from a call that resolves the link.
fn remove_entry_progress(
    p: &Path,
    meta: &std::fs::Metadata,
    done: &AtomicU64,
    current: &Mutex<String>,
) -> Result<(), String> {
    if is_reparse_point(meta) {
        *current.lock().unwrap() = p.to_string_lossy().into_owned();
        remove_link_progress(p, meta, done)
    } else if meta.is_dir() {
        remove_dir_progress(p, done, current)
    } else {
        *current.lock().unwrap() = p.to_string_lossy().into_owned();
        remove_file_progress(p, done)
    }
}

/// Depth-first removal that keeps going after an error and reports the first one. `dir` itself must not be a
/// reparse point (see [`remove_entry_progress`]).
fn remove_dir_progress(dir: &Path, done: &AtomicU64, current: &Mutex<String>) -> Result<(), String> {
    let mut first_err = None;
    match std::fs::read_dir(dir) {
        Ok(rd) => {
            for entry in rd.flatten() {
                let r = match entry.metadata() {
                    Ok(meta) => remove_entry_progress(&entry.path(), &meta, done, current),
                    Err(e) => Err(e.to_string()),
                };
                if let Err(e) = r {
                    first_err.get_or_insert(e);
                }
            }
        }
        Err(e) => first_err = Some(e.to_string()),
    }
    match std::fs::remove_dir(dir) {
        Ok(()) => first_err.map_or(Ok(()), Err),
        Err(e) => Err(first_err.unwrap_or_else(|| e.to_string())),
    }
}

/// `C:\Windows\...` and the like.
pub fn is_system(tree: &Tree, id: NodeId) -> bool {
    let anc = tree.ancestors(id);
    // ancestors()[0] is the scan root; system folders are only recognised under a volume root
    let root = tree.name(ROOT);
    let volume_root = root.len() <= 3 && root.as_bytes().get(1) == Some(&b':');
    if volume_root && let Some(&first) = anc.get(1) {
        return SYSTEM_DIRS.iter().any(|d| tree.name(first).eq_ignore_ascii_case(d));
    }
    let p = tree.path(id).to_lowercase().replace('/', "\\");
    SYSTEM_DIRS
        .iter()
        .any(|d| p.contains(&format!(":\\{d}\\")) || p.ends_with(&format!(":\\{d}")))
}

/// Drops ids whose ancestor is also in the list (deleting the folder deletes them anyway).
fn top_level(tree: &Tree, ids: &[NodeId]) -> Vec<NodeId> {
    let set: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
    let mut out: Vec<NodeId> = ids
        .iter()
        .copied()
        .filter(|&id| id != ROOT && !tree.is_removed(id))
        .filter(|&id| !tree.ancestors(id).iter().rev().skip(1).any(|a| set.contains(a)))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

impl App {
    pub fn request_delete(&mut self, ids: Vec<NodeId>, permanent: bool) {
        let Some(data) = self.data.clone() else { return };
        if self.compress.running() {
            self.toast("Дождитесь окончания сжатия", ToastKind::Info);
            return;
        }
        let tree = &data.out.tree;
        let ids = top_level(tree, &ids);
        if ids.is_empty() {
            if self.selected == Some(ROOT) {
                self.toast("Корневую папку сканирования удалить нельзя", ToastKind::Error);
            }
            return;
        }
        let pending = Pending {
            size: ids.iter().map(|&i| tree.node(i).size).sum(),
            system: ids.iter().any(|&i| is_system(tree, i)),
            ids,
            permanent: cfg!(windows) && permanent,
            empty_bin: false,
            link: false,
            scan: self.scans,
        };
        self.delete.pending = Some(pending);
    }

    /// Offers to replace the ticked duplicates by hard links to the copies that are kept.
    pub fn request_hardlink(&mut self, ids: Vec<NodeId>) {
        let Some(data) = self.data.clone() else { return };
        let ids: Vec<NodeId> = ids.into_iter().filter(|i| data.dup_keep.contains_key(i)).collect();
        // Databases, logs and settings are rewritten in place: one shared file would corrupt the other copy.
        let tree = &data.out.tree;
        let (ids, mutable): (Vec<NodeId>, Vec<NodeId>) = ids.into_iter().partition(|&i| {
            let keep = data.dup_keep[&i];
            spacetree_core::dupes::hardlink_allowed(std::path::Path::new(tree.name(i)))
                && spacetree_core::dupes::hardlink_allowed(std::path::Path::new(tree.name(keep)))
        });
        if !mutable.is_empty() {
            self.toast(
                format!(
                    "Пропущено {}: изменяемые форматы (.db, .log, .json, .ini…) нельзя склеивать ссылками",
                    mutable.len()
                ),
                ToastKind::Info,
            );
        }
        if ids.is_empty() {
            return;
        }
        self.delete.pending = Some(Pending {
            size: ids.iter().map(|&i| data.out.tree.node(i).size).sum(),
            ids,
            permanent: false,
            empty_bin: false,
            link: true,
            system: false,
            scan: self.scans,
        });
    }

    pub fn request_empty_bin(&mut self, bins: Vec<NodeId>) {
        let Some(data) = self.data.clone() else { return };
        let size = bins.iter().map(|&i| data.out.tree.node(i).size).sum();
        self.delete.pending = Some(Pending {
            ids: bins,
            permanent: true,
            empty_bin: true,
            link: false,
            size,
            system: false,
            scan: self.scans,
        });
    }

    fn start_delete(&mut self, p: Pending) {
        if crate::settings::is_demo() {
            self.toast("В демо-режиме ничего не удаляется", ToastKind::Info);
            return;
        }
        if p.scan != self.scans {
            self.toast(
                "Список изменился после пересканирования — выберите файлы заново",
                ToastKind::Error,
            );
            return;
        }
        let Some(data) = self.data.clone() else { return };
        let tree = &data.out.tree;
        // (node, path, is the recycle-bin folder whose children go away)
        let jobs: Vec<(NodeId, String, u64)> = p
            .ids
            .iter()
            .map(|&i| (i, tree.path(i), weight(tree.node(i).size, tree.node(i).files)))
            .collect();
        let keep_paths: Vec<String> = if p.link {
            p.ids.iter().map(|i| tree.path(data.dup_keep[i])).collect()
        } else {
            Vec::new()
        };
        if jobs.iter().map(|j| &j.1).chain(keep_paths.iter()).any(|name| {
            name.contains(char::REPLACEMENT_CHARACTER) || name.chars().any(char::is_control)
        }) {
            self.toast("Операция отменена из-за неоднозначного имени", ToastKind::Error);
            return;
        }
        if !cfg!(windows) && (p.permanent || p.link || p.empty_bin) {
            self.toast("Доступен только перенос в корзину", ToastKind::Error);
            return;
        }
        // The bins shown in the dialog are on the scanned volume; only that drive's bin is emptied.
        let bin_drive = p.ids.first().and_then(|&b| bin_drive_of(&tree.path(b)));
        if p.empty_bin && bin_drive.is_none() {
            self.toast("Не удалось определить диск корзины", ToastKind::Error);
            return;
        }
        let bin_drive = bin_drive.unwrap_or('C');
        let bin_children: Vec<NodeId> = if p.empty_bin {
            p.ids.iter().flat_map(|&b| tree.children(b).to_vec()).collect()
        } else {
            Vec::new()
        };
        let (tx, rx) = channel();
        let done = Arc::new(AtomicU64::new(0));
        let current = Arc::new(Mutex::new(String::new()));
        let total = jobs.iter().map(|j| j.2).sum::<u64>().max(1);
        let (d2, c2) = (done.clone(), current.clone());
        let (permanent, empty_bin, link, scan) = (p.permanent, p.empty_bin, p.link, p.scan);
        let disk_path = data.root_path.clone();
        std::thread::spawn(move || {
            let mut out = Outcome {
                scan,
                removed: Vec::new(),
                linked: Vec::new(),
                failed: Vec::new(),
                recycled: !permanent && !empty_bin && !link,
                free_before: spacetree_core::disk_space(&disk_path).map(|(_, free)| free),
                free_after: None,
            };
            if link {
                for ((id, path, w), keep) in jobs.into_iter().zip(keep_paths) {
                    *c2.lock().unwrap() = path.clone();
                    let (keep, dup) = (spacetree_core::fs_path(&keep), spacetree_core::fs_path(&path));
                    match spacetree_core::dupes::replace_with_hardlink(&keep, &dup) {
                        Ok(()) => out.linked.push(id),
                        Err(e) => out.failed.push((path, e.to_string())),
                    }
                    d2.fetch_add(w, Relaxed);
                }
            } else if empty_bin {
                match winint::empty_recycle_bin(bin_drive) {
                    Ok(()) => out.removed = bin_children,
                    Err(e) => out.failed.push(("Корзина".into(), e)),
                }
            } else {
                for (id, path, w) in jobs {
                    *c2.lock().unwrap() = path.clone();
                    let fs = spacetree_core::fs_path(&path);
                    let p = fs.as_path();
                    let before = d2.load(Relaxed);
                    let res = if permanent {
                        match std::fs::symlink_metadata(p) {
                            Ok(meta) => remove_entry_progress(p, &meta, &d2, &c2),
                            Err(e) => Err(e.to_string()),
                        }
                    } else if cfg!(windows) && !recycle_safe(&path) {
                        Err(
                            "имя оканчивается точкой или пробелом — Корзина такие не принимает, удалите безвозвратно"
                                .into(),
                        )
                    } else {
                        winint::recycle(&path)
                    };
                    // What matters is whether it is gone: a folder may be deleted only partially.
                    match deletion_status(std::fs::symlink_metadata(p), res) {
                        Ok(()) => {
                            crate::diag::info(format!("cleanup scan={scan} node={id} permanent={permanent} absent=true"));
                            out.removed.push(id);
                        }
                        Err(why) => out.failed.push((path, why)),
                    }
                    // The estimate may differ from reality: land exactly on the job's share.
                    d2.store(before + w, Relaxed);
                }
            }
            out.free_after = spacetree_core::disk_space(&disk_path).map(|(_, free)| free);
            let _ = tx.send(out);
        });
        self.delete.running = Some(Running {
            rx,
            done,
            total,
            current,
            started: Instant::now(),
        });
    }

    pub fn poll_delete(&mut self) {
        if let Some(r) = &self.delete.running {
            match r.rx.try_recv() {
                Ok(o) => {
                    crate::diag::info(format!(
                        "delete finished: {} removed, {} linked, {} failed",
                        o.removed.len(),
                        o.linked.len(),
                        o.failed.len()
                    ));
                    for (path, why) in &o.failed {
                        crate::diag::warn(format!("cleanup failed for {path:?}: {why:?}"));
                    }
                    self.delete.running = None;
                    self.delete.waiting = Some(o);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.delete.running = None;
                    self.toast("Удаление прервалось", ToastKind::Error);
                }
            }
        }
        let outcome = match self.delete.take_waiting(self.scans) {
            None => return,
            Some(Ok(o)) => o,
            Some(Err(stale)) => {
                self.toast(
                    format!(
                        "Удаление завершено (удалено {}, ошибок {}), дерево уже пересканировано — нажмите F5",
                        stale.removed.len() + stale.linked.len(),
                        stale.failed.len()
                    ),
                    ToastKind::Info,
                );
                return;
            }
        };
        let Some(data) = self.data.as_mut().and_then(std::sync::Arc::get_mut) else {
            self.delete.waiting = Some(outcome); // a background reader still holds the tree; retry next frame
            return;
        };
        let mut link_toast = None;
        if !outcome.linked.is_empty() {
            let linked: std::collections::HashSet<NodeId> = outcome.linked.iter().copied().collect();
            let saved: u64 = linked.iter().map(|&i| data.out.tree.node(i).size).sum();
            if let Some(sets) = &mut data.dup_sets {
                for s in sets.iter_mut() {
                    s.items.retain(|i| !linked.contains(i));
                }
                sets.retain(|s| s.items.len() > 1);
            }
            data.merge_dups();
            data.disk = spacetree_core::disk_space(&data.root_path);
            link_toast = Some(format!(
                "Заменено жёсткими ссылками: {} · размер копий {}",
                outcome.linked.len(),
                human_size(saved)
            ));
        }
        let before = data.out.tree.root_stats().0;
        for &id in &outcome.removed {
            data.out.tree.remove(id);
        }
        let removed_size = before - data.out.tree.root_stats().0;
        if !outcome.removed.is_empty() {
            data.reanalyze();
        }
        self.tree_changed();
        if let Some(t) = link_toast {
            self.toast(
                format!("{t} · {}", space_change(outcome.free_before, outcome.free_after)),
                ToastKind::Success,
            );
        }
        if !outcome.removed.is_empty() {
            self.toast(
                format!(
                    "{} · {}",
                    removal_summary(outcome.recycled, outcome.removed.len(), removed_size),
                    space_change(outcome.free_before, outcome.free_after)
                ),
                ToastKind::Success,
            );
        }
        if let Some((path, why)) = outcome.failed.first() {
            let more = if outcome.failed.len() > 1 {
                format!(" (и ещё {})", outcome.failed.len() - 1)
            } else {
                String::new()
            };
            self.toast(format!("Не удалось удалить {path}: {why}{more}"), ToastKind::Error);
        }
    }

    /// Confirmation modal and progress modal.
    pub fn delete_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(r) = &self.delete.running {
            let done = r.done.load(Relaxed);
            let current = r.current.lock().unwrap().clone();
            let slow = r.started.elapsed().as_millis() > 300; // don't flash a dialog for quick deletions
            let total = r.total;
            if slow {
                egui::Modal::new(Id::new("deleting")).show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new());
                        ui.label(RichText::new("Удаление…").strong());
                    });
                    ui.add(
                        egui::ProgressBar::new((done as f64 / total.max(1) as f64).min(1.0) as f32).show_percentage(),
                    );
                    ui.label(RichText::new(current).weak().small());
                });
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
            return;
        }
        let Some(p) = &mut self.delete.pending else { return };
        let Some(data) = self.data.clone() else { return };
        let tree = &data.out.tree;
        let mut decision = None;
        egui::Modal::new(Id::new("confirm_delete")).show(ctx, |ui| {
            ui.set_width(480.0);
            let title = if p.empty_bin {
                "Очистить корзину?".to_owned()
            } else if p.link {
                format!("Заменить копии жёсткими ссылками ({})?", p.ids.len())
            } else if p.ids.len() == 1 {
                format!("Удалить «{}»?", tree.name(p.ids[0]))
            } else {
                format!("Удалить {} объектов?", p.ids.len())
            };
            ui.label(RichText::new(title).size(17.0).strong());
            ui.label(format!("Размер выбранных объектов: {}", human_size(p.size)));
            if !p.permanent && !p.empty_bin && !p.link {
                ui.label("Корзина не освобождает место сразу. Снимки и общие блоки могут сохранить данные.");
            } else {
                ui.label("Прирост свободного места может отличаться от размера файлов.");
            }
            ui.add_space(4.0);
            if !p.empty_bin {
                let row_height = ui.text_style_height(&egui::TextStyle::Body);
                egui::ScrollArea::both().max_height(180.0).show_rows(
                    ui, row_height, p.ids.len(), |ui, rows| {
                        for &id in &p.ids[rows] {
                            ui.add(egui::Label::new(format!("{:?}  ·  {}", tree.path(id), human_size(tree.node(id).size))).extend());
                        }
                    },
                );
                #[cfg(target_os = "linux")]
                ui.label("Только обычные файлы внутри домашнего каталога, кроме скрытых путей. Проверьте список перед переносом.");
                ui.add_space(4.0);
                if p.link {
                    ui.label(
                        "Все имена файлов останутся на местах, программы подмены не заметят, но на диске                          будет храниться одна копия данных. Права и атрибуты копий станут как у сохраняемого файла;                          изменение одного из файлов изменит и остальные. Работает только в пределах одного NTFS-тома.",
                    );
                } else if cfg!(windows) {
                    ui.checkbox(&mut p.permanent, "Удалить безвозвратно, минуя корзину");
                }
            }
            if p.system {
                ui.label(
                    RichText::new(
                        "⚠ Среди выбранного есть файлы Windows или установленных программ. Их удаление может \
                         сломать систему или приложения.",
                    )
                    .color(theme::REVIEW),
                );
            }
            if p.link {
            } else if p.permanent {
                ui.label(RichText::new("Восстановить файлы после этого будет нельзя.").color(theme::REVIEW));
            } else if !p.empty_bin {
                ui.label(RichText::new("Файлы попадут в корзину — их можно будет восстановить.").weak());
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = if p.empty_bin {
                    "Очистить"
                } else if p.link {
                    "Заменить ссылками"
                } else if p.permanent {
                    "Удалить навсегда"
                } else {
                    "В корзину"
                };
                let danger = ui.add(
                    egui::Button::new(RichText::new(label).color(Color32::WHITE).strong()).fill(if p.permanent {
                        theme::REVIEW
                    } else {
                        theme::ACCENT
                    }),
                );
                if danger.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    decision = Some(true);
                }
                if ui.button("Отмена").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    decision = Some(false);
                }
            });
        });
        match decision {
            Some(true) => {
                let p = self.delete.pending.take().unwrap();
                self.start_delete(p);
            }
            Some(false) => self.delete.pending = None,
            None => {}
        }
    }
}

/// Drive letter of a `$Recycle.Bin` folder path (`C:\$Recycle.Bin`, `\\?\C:\$Recycle.Bin`).
fn bin_drive_of(path: &str) -> Option<char> {
    let p = path.strip_prefix(r"\\?\").unwrap_or(path);
    let mut it = p.chars();
    let d = it.next().filter(char::is_ascii_alphabetic)?;
    (it.next() == Some(':')).then_some(d.to_ascii_uppercase())
}

/// The recycle bin (SHFileOperation) only takes Win32 paths, whose normalisation strips trailing dots and spaces
/// from names: for such a name it would act on a different file.
fn recycle_safe(path: &str) -> bool {
    path.split(['\\', '/']).skip(1).all(|c| !c.ends_with(['.', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_report_handles_missing_and_negative_measurements() {
        assert!(space_change(None, Some(20)).contains("недоступно"));
        assert!(space_change(Some(20), None).contains("недоступно"));
        assert!(space_change(Some(20), Some(10)).contains("−"));
        assert!(space_change(Some(10), Some(20)).contains("+"));
        assert!(!space_change(Some(20), Some(20)).contains("освобождено"));
        assert!(removal_summary(true, 2, 20).contains("Перемещено в корзину"));
        assert!(!removal_summary(true, 2, 20).contains("освобождено"));
        assert!(removal_summary(false, 1, 20).contains("Удалено объектов: 1"));
    }

    #[test]
    fn metadata_errors_do_not_confirm_deletion() {
        use std::io::{Error, ErrorKind};
        assert!(deletion_status(Err(Error::from(ErrorKind::NotFound)), Ok(())).is_ok());
        assert!(deletion_status(Err(Error::from(ErrorKind::PermissionDenied)), Ok(())).is_err());
        assert!(deletion_status(Err(Error::from(ErrorKind::Other)), Ok(())).is_err());
    }

    fn outcome(scan: u64) -> Outcome {
        Outcome {
            scan,
            removed: vec![7],
            linked: Vec::new(),
            failed: Vec::new(),
            recycled: false,
            free_before: None,
            free_after: None,
        }
    }

    /// Node ids of a finished deletion must not be applied to a tree from a later scan.
    #[test]
    fn outcome_of_a_replaced_tree_is_not_applied() {
        let mut d = DeleteState {
            waiting: Some(outcome(1)),
            ..Default::default()
        };
        assert!(matches!(d.take_waiting(2), Some(Err(_))));
        d.waiting = Some(outcome(2));
        assert!(matches!(d.take_waiting(2), Some(Ok(o)) if o.removed == [7]));
        assert!(d.take_waiting(2).is_none());
    }

    #[test]
    fn installing_a_tree_drops_the_pending_confirmation() {
        let mut d = DeleteState {
            pending: Some(Pending {
                ids: vec![3],
                permanent: true,
                empty_bin: false,
                link: false,
                size: 0,
                system: false,
                scan: 1,
            }),
            ..Default::default()
        };
        d.tree_replaced();
        assert!(d.idle());
    }

    /// NTFS allows `a.` next to `a`; Win32 path normalisation turns `a.` into `a`.
    #[cfg(windows)]
    #[test]
    fn name_with_trailing_dot_deletes_itself_not_its_twin() {
        let dir = std::env::temp_dir().join(format!("spacetree-dot-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let base = dir.to_str().unwrap().to_owned();
        let verbatim = |name: &str| std::path::PathBuf::from(format!(r"\\?\{base}\{name}"));
        std::fs::write(verbatim("a"), b"keep me").unwrap();
        std::fs::write(verbatim("a."), b"delete me").unwrap();
        std::fs::create_dir(verbatim("d ")).unwrap();
        std::fs::write(verbatim(r"d \f"), b"x").unwrap();
        std::fs::create_dir(verbatim("d")).unwrap();
        std::fs::write(verbatim(r"d\keep"), b"x").unwrap();

        let done = AtomicU64::new(0);
        let tree_path = |name: &str| format!(r"{base}\{name}"); // what Tree::path returns
        remove_file_progress(&spacetree_core::fs_path(&tree_path("a.")), &done).unwrap();
        remove_dir_progress(&spacetree_core::fs_path(&tree_path("d ")), &done, &Mutex::default()).unwrap();

        assert_eq!(std::fs::read(verbatim("a")).unwrap(), b"keep me");
        assert!(std::fs::symlink_metadata(verbatim("a.")).is_err());
        assert!(verbatim(r"d\keep").exists());
        assert!(std::fs::symlink_metadata(verbatim("d ")).is_err());
        let _ = std::fs::remove_dir_all(format!(r"\\?\{base}"));
    }

    fn mklink_junction(link: &Path, target: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink /J failed");
    }

    /// A junction inside a deleted folder must be unlinked, not followed: its target keeps its files.
    #[cfg(windows)]
    #[test]
    fn junction_is_removed_without_touching_its_target() {
        let base = std::env::temp_dir().join(format!("spacetree-junction-test-{}", std::process::id()));
        let (victim, doomed) = (base.join("victim"), base.join("doomed"));
        std::fs::create_dir_all(victim.join("sub")).unwrap();
        std::fs::write(victim.join("sub").join("precious.txt"), b"keep").unwrap();
        std::fs::create_dir_all(&doomed).unwrap();
        std::fs::write(doomed.join("junk.txt"), b"x").unwrap();
        mklink_junction(&doomed.join("link"), &victim);

        let done = AtomicU64::new(0);
        let cur = Mutex::default();
        let meta = std::fs::symlink_metadata(&doomed).unwrap();
        remove_entry_progress(&doomed, &meta, &done, &cur).unwrap();
        assert!(std::fs::symlink_metadata(&doomed).is_err());
        assert_eq!(std::fs::read(victim.join("sub").join("precious.txt")).unwrap(), b"keep");

        // A junction handed over as the top-level item is unlinked as well.
        let link2 = base.join("link2");
        mklink_junction(&link2, &victim);
        let meta = std::fs::symlink_metadata(&link2).unwrap();
        remove_entry_progress(&link2, &meta, &done, &cur).unwrap();
        assert!(std::fs::symlink_metadata(&link2).is_err());
        assert!(victim.join("sub").join("precious.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn bin_drive_is_taken_from_the_volume_not_the_first_character() {
        assert_eq!(bin_drive_of(r"C:\$Recycle.Bin"), Some('C'));
        assert_eq!(bin_drive_of(r"\\?\d:\$Recycle.Bin"), Some('D'));
        assert_eq!(bin_drive_of(r"\\server\share\$Recycle.Bin"), None);
    }

    #[test]
    fn recycle_bin_refuses_names_it_would_mangle() {
        assert!(recycle_safe(r"C:\x\a.txt"));
        assert!(recycle_safe(r"C:\"));
        assert!(!recycle_safe(r"C:\x\a."));
        assert!(!recycle_safe(r"C:\dir \a.txt"));
    }
}
