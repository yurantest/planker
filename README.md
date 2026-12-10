# planker

Док-панель для Wayland и X11 на Rust (GTK4 + gtk4-layer-shell).
Поддерживает темы оригинального Plank (формат `dock.theme`).

## Возможности

- Оригинальные темы Plank (`dock.theme`)
- Wayland (layer-shell) + X11 (безрамочное окно)
- Zoom при наведении, bounce при запуске
- **Правильная вставка иконок** — раздвигание и позиция дропа
- **Fade-out** при выносе иконки за пределы дока
- **Папки** — создаются перетаскиванием одной иконки на другую
  - Открытие в режиме Grid (по умолчанию)
  - Можно будет выбрать Fan для каждой папки
- **Бэкап** — кнопка в настройках сохраняет `config.json` в `~/.config/planker/backups/`

## Сборка

```bash
./build.sh
./dist/planker --backend gtk
```

## Темы

Скопируйте папку темы в `~/.local/share/plank/themes/` (или
`~/.local/share/planker/themes/`). Тема появится в Настройках → Тема.

## Папки

1. Перетащите одну иконку **на** другую → создаётся папка.
2. Клик по папке открывает Grid-popover.
3. Перетащите папку за пределы дока → она растворится и удалится.

## Wayland / X11

Пути **жёстко изолированы** (не влияют друг на друга):

| | Wayland + layer-shell | X11 / Wayland без layer-shell |
|--|----------------------|-------------------------------|
| Детекция | `WAYLAND_DISPLAY` / `XDG_SESSION_TYPE` **и** `gtk4_layer_shell::is_supported()` | иначе |
| Поверхность | `init_layer_shell`, anchor, Layer Bottom/Top | frameless `ApplicationWindow` |
| Smart Overlay / Autohide | да (trigger-окно + смена layer) | нет (док всегда виден) |
| Тема дока / иконки GTK | общие, из системы и `dock.theme` | то же |

При запуске в stderr пишется выбранный backend и имена `gtk-theme` / `icon-theme`.
Если Smart Overlay «пропал» на Plasma Wayland — смотрите, что в логе:
`Wayland+layer-shell` (норма) или `без layer-shell` / `X11` (приложение не в нативном Wayland).

## Скриншоты
<img width="1355" height="157" alt="image" src="https://github.com/user-attachments/assets/213797c9-dc16-477c-ba47-ba873a4edf70" />
<img width="588" height="114" alt="image" src="https://github.com/user-attachments/assets/4b0b3ce6-2e64-4c3f-aa72-0f823cdc510f" />

<img width="221" height="397" alt="image" src="https://github.com/user-attachments/assets/5f5c77e9-6f19-46ce-8963-bac90e36a23d" />
<img width="468" height="581" alt="image" src="https://github.com/user-attachments/assets/b58a075d-e78a-42bf-ae3c-3e0e7f6be5cf" />
<img width="464" height="588" alt="image" src="https://github.com/user-attachments/assets/69c79b01-6403-4ea4-be7c-05959f5c0b62" />





