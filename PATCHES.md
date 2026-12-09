# planker — изменения v0.8.0-dev

Надстройка над v0.7.0-dev.

## Что добавлено

### Папки
- `DockItem` расширен: `is_folder`, `children`, `folder_view` (Grid / Fan).
- Создание папки: перетащи одну иконку **на** другую.
- Если цель уже папка — элемент добавляется внутрь.
- Клик по папке открывает Grid-popover.
- На иконке папки рисуется маленький индикатор.

### Правильная вставка
- При дропе файла с рабочего стола иконки **раздвигаются**.
- Новая иконка встаёт в позицию курсора, а не всегда в конец.
- `preview_insert_at` + щель в `compute_frame`.

### Fade-out при удалении
- Вынос иконки за пределы дока → короткая анимация растворения (scale + alpha).
- После анимации элемент удаляется из конфига.

### Бэкап
- В настройках кнопка «Бэкап…».
- Сохраняет текущий `config.json` в `~/.config/planker/backups/planker-backup-<ts>.json`.

## Сборка

```bash
cd planker
cargo build --release -p planker
# или
./build.sh
```

Патчи не компилировались в среде подготовки (нет GTK4 / layer-shell).
Соберите локально и проверьте:

1. Дроп файла на док → вставка в нужное место, раздвигание.
2. Вынос иконки → fade-out.
3. Перетаскивание одной иконки на другую → папка.
4. Клик по папке → Grid.
5. Кнопка «Бэкап…» в настройках.


## Исправление повторной активации приложений из трея

- `smart_launch()` больше не использует наличие процесса в `/proc` как причину отменять запуск.
- Сначала Planker пытается найти и активировать реальное окно приложения.
- Если окно не найдено (в том числе когда приложение скрыто в системный трей), Planker повторно отправляет запрос запуска через соответствующий `.desktop`-файл (`gio launch`, затем `gtk-launch`), чтобы single-instance приложение могло показать своё окно.
- Проверка процессов остаётся отдельной логикой для индикаторов запущенных приложений и обнаружения незакреплённых приложений.
- Пункт «Новое окно» (`launch_new_instance()`) не менялся.

Проверка сборки в среде подготовки не выполнена: `cargo` отсутствует. Требуется локально собрать и проверить на приложении, которое умеет сворачиваться в трей (например, Telegram или Discord).

## Снижение задержек при наведении и прокрутке дока

- Периодическое обновление статусов и поиск незакреплённых приложений перенесены из GTK-потока в фоновый поток.
- GTK получает готовый результат через канал; выполнение `kdotool`, `wmctrl`, `hyprctl`, `swaymsg` и чтение `.desktop` больше не блокируют обработку движения мыши и отрисовку.
- `desktop_window_ids()` теперь определяет активное окружение и вызывает только соответствующий инструмент: Hyprland, Sway, KDE Wayland (`kdotool`) либо X11 (`wmctrl`), вместо запуска всех инструментов подряд.
- Кеш декодированных исходных иконок сохранён; исправление не меняет внешний вид и анимацию масштаба.

Сборка не проверена в среде подготовки (Cargo/Rust отсутствуют). Проверьте локально плавность наведения и появление/исчезновение незакреплённых приложений.

## Drag-and-drop / folders follow-up

- Internal icon drags now compute an insertion slot from the layout with the dragged icon removed, and expose that slot through the same animated insertion gap used by external drops.
- The dragged icon is rendered independently under the pointer, so its original slot is not left occupied during the drag.
- Folder creation now requires a much tighter drop near the center of another icon; normal reordering between icons inserts at the animated slot.
- Added a folder context-menu recovery action: “Извлечь все значки из папки” restores every child to the dock in the folder's former position.
