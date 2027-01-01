# SpaceTree на Linux

## Сборка и установка

Понадобятся Rust stable с поддержкой edition 2024, Cargo, компоновщик, системные библиотеки Wayland или X11, OpenGL и xkbcommon. Для диалога выбора папки в Plasma нужен работающий портал KDE. Состав зависимостей перечислен в [PKGBUILD](../packaging/arch/PKGBUILD). Проверьте свободное место и на разделе сборки, и в домашнем каталоге, где Cargo хранит кеш.

```sh
git clone --branch modernize/linux-v2 --single-branch https://github.com/ahsoggg/spacetree.git
cd spacetree
df -h . "$HOME"
cargo build --locked --release --workspace
target/release/SpaceTree --demo
target/release/spacetree-cli scan "$HOME/Downloads" --dry-run --timings
```

Для Arch или CachyOS вместо прямой сборки выполните из корня репозитория следующие команды в обычной пользовательской сессии.

```sh
cd packaging/arch
makepkg
```

Рецепт копирует исходники из этой рабочей копии. Команда собирает пакет и запускает тесты. Она не устанавливает пакет. Проверьте содержимое архива через `pacman -Qlp имя-пакета.pkg.tar.zst`. Для установки проверенного пакета используется `sudo pacman -U имя-пакета.pkg.tar.zst`. Пакет добавляет команду SpaceTree в меню приложений и действие для локальных папок Dolphin. Переход к файлам работает через стандартный файловый менеджер XDG. В Plasma масштаб задаёт рабочий стол. Не запускайте GUI с sudo.

## Как читать результаты

- При выборе корня обход читает текущую таблицу монтирования из procfs. Вложенные точки, включая bind, отображаются как ссылки. Отдельно выберите нужную точку, например /home. Несколько точек могут относиться к одному устройству. Складывать их ёмкости нельзя.
- Размер данных равен сумме длин файлов. В выделенном месте учитываются блоки по 512 байт. Для разреженных файлов значения могут отличаться на порядки. Жёсткие ссылки с одинаковыми устройством и inode учитываются один раз. При параллельном обходе любое из имён может стать первым.
- На Btrfs том может содержать снимки, общие экстенты и сжатые данные. SpaceTree не определяет эксклюзивные блоки, квоты подтомов или точный выигрыш от удаления. Свободное место тома включает зарезервированные блоки. Оно может превышать доступное обычному пользователю.
- При переносе в корзину GIO данные остаются на диске. Отказ GIO не приводит к безвозвратному удалению. Перед подтверждением проверьте список. Не выполняйте очистку в каталогах, которые параллельно меняют недоверенные процессы.
- Папки менеджера пакетов, системные пути и скрытые каталоги исключены из доступных операций корзины Linux. Подсказки основаны на именах и признаках программ. Проверяйте назначение каждой находки.
- Настройки и история хранятся в ~/.config/spacetree. Они могут содержать пути. MCP наследует права пользователя. Подключайте его только к доверенному клиенту, который вправе видеть имена файлов. Локальный адрес Ollama сам по себе не гарантирует, что выбранная модель работает без облачного сервиса.

## English

Use stable Rust with edition 2024 support. Check available space before building. From the repository root run `cargo build --locked --release --workspace`, then `target/release/SpaceTree --demo`. For Arch, run `makepkg` in `packaging/arch` from this checkout. Inspect the archive with `pacman -Qlp` before installing with `pacman -U` as administrator. Start SpaceTree as your normal desktop user. Use the KDE portal for the folder picker and set Dolphin as the default XDG file manager. The package includes application and Dolphin entries.

Select nested mounts separately. Bind aliases can share capacity. Hardlinks count once. Allocated bytes use 512-byte blocks. Shared extents, snapshots and compression prevent reliable recovery estimates. Free volume bytes include reserved blocks. GIO trash can retain all allocated data. Avoid cleanup in directories under concurrent modification. User settings and history may contain paths. Only use MCP with trusted clients. A local Ollama endpoint can still use a cloud-backed model.
