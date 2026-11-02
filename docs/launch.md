# SpaceTree: download-page copy and demo

Draft only. No publication or performance claims until release validation.

## Russian download page

**Куда исчезло место на диске?**

SpaceTree показывает большие папки, изменения с прошлого сканирования и кандидатов на очистку. Вы сами выбираете, что удалять, и видите последствия перед подтверждением.

**Скачать для Windows** — installer and portable executable links must point to the same verified GitHub release. Show its version, release date, file sizes and checksums beside the links.

- **Что занимает место:** дерево папок, карта диска и крупнейшие файлы.
- **Что выросло:** сравнение с сохранёнными сканированиями.
- **Что можно освободить:** объяснения категорий, проверка дубликатов по содержимому и удаление с подтверждением.

Бесплатный проект с открытым исходным кодом под MIT / Apache-2.0. Для обычного обхода папок права администратора не нужны. Прямое чтение MFT на NTFS требует повышения прав.

### Your data

Обычное сканирование выполняется на компьютере. Необязательный ИИ выключен по умолчанию: Ollama работает локально, а выбранный пользователем Claude отправляет имена, размеры и даты в облачный сервис. История сканирований и диагностические журналы могут содержать пути файлов. Проверяйте их перед отправкой отчёта об ошибке.

### Before cleanup

Кандидат на очистку не обязательно ненужный файл. Закройте приложения перед очисткой их кэша; проверьте загрузки и личные данные. Перемещение в корзину позволяет вернуть файлы и обычно не освобождает место до её очистки. Фактический прирост свободного места может отличаться от суммы размеров файлов.

## Thirty-second demonstration

Use the built-in demo data; do not expose real paths. Label all sizes as illustrative.

1. 0–5 s: show the disk-space problem and choose a demo disk.
2. 5–12 s: find the largest folder, type a filename fragment, show the responsive search.
3. 12–19 s: open growth history and identify the growing folder.
4. 19–26 s: open cleanup, explain one cache category and show the confirmation dialog; do not present simulated deletion as a real measurement.
5. 26–30 s: show the download URL and the supported Windows platform.

## Release checklist

- Run workspace tests, lint and Windows GUI smoke checks.
- Validate installer and portable executable on a clean Windows account.
- Verify signing/update verification; document any SmartScreen prompt honestly.
- Use current screenshots and measured benchmark results with hardware and methodology.
- Have 5–10 volunteers complete a real task; record confusion and failures with consent, without collecting file paths.
- Submit package manifests and community posts only after explicit publication approval.
