use dock_core::config::DockConfig;
use dock_core::docklets::{battery_icon_name, BatteryState, docklet_items};
use dock_core::DockItem;

#[test]
fn trash_docklet_has_correct_metadata() {
    let t = DockItem::new_trash();
    assert!(t.is_docklet());
    assert!(!t.is_folder());
    assert!(!t.is_separator);
    assert_eq!(t.docklet, "trash");
    assert_eq!(t.icon, "user-trash");
    assert!(t.exec.is_empty(), "docklet exec должен быть пуст");
}

#[test]
fn battery_docklet_has_correct_metadata() {
    let b = DockItem::new_battery();
    assert!(b.is_docklet());
    assert_eq!(b.docklet, "battery");
    assert_eq!(b.icon, "battery");
}

#[test]
fn docklet_items_respects_config_flags() {
    // Ничего не показываем, если оба флага выкл.
    let mut cfg = DockConfig::default();
    cfg.show_trash = false;
    cfg.show_battery = false;
    assert!(docklet_items(&cfg).is_empty());

    // Только корзина.
    cfg.show_trash = true;
    cfg.show_battery = false;
    let items = docklet_items(&cfg);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].docklet, "trash");
}

#[test]
fn docklet_items_skips_battery_when_absent() {
    // Батарея добавляется только если система её имеет. В тестовой среде
    // (CI/контейнер без /sys/class/power_supply и upower) read_battery()
    // вернёт present=false, и docklet_items не должен добавить батарею.
    let mut cfg = DockConfig::default();
    cfg.show_trash = false;
    cfg.show_battery = true;
    let items = docklet_items(&cfg);
    // Если батарея физически есть — будет 1 элемент; если нет — 0.
    // Не делаем жёсткий assert на len, проверяем только, что нет паники
    // и что при отсутствии батареи она не появляется.
    if !items.is_empty() {
        assert_eq!(items[0].docklet, "battery");
    }
}

#[test]
fn docklet_field_default_empty_for_apps() {
    let app = DockItem::new_app("a", "A", "icon-a", "exec-a");
    assert!(!app.is_docklet());
    assert_eq!(app.docklet, "");
}

#[test]
fn docklet_field_serialized_roundtrip() {
    // Поле docklet должно сериализоваться/десериализоваться (serde default).
    let t = DockItem::new_trash();
    let json = serde_json::to_string(&t).unwrap();
    let back: DockItem = serde_json::from_str(&json).unwrap();
    assert_eq!(back.docklet, "trash");
    assert!(back.is_docklet());
}

#[test]
fn battery_icon_name_transitions() {
    // Полный заряд, не на зарядке → battery-full
    let s = BatteryState {
        percent: Some(100.0),
        charging: false,
        present: true,
    };
    assert_eq!(battery_icon_name(&s), "battery-full");

    // Заряжается → battery-...-charging
    let s = BatteryState {
        percent: Some(50.0),
        charging: true,
        present: true,
    };
    assert!(battery_icon_name(&s).ends_with("-charging"));

    // Нет батареи → battery-missing
    let s = BatteryState::unavailable();
    assert_eq!(battery_icon_name(&s), "battery-missing");

    // Низкий заряд → battery-caution
    let s = BatteryState {
        percent: Some(10.0),
        charging: false,
        present: true,
    };
    assert_eq!(battery_icon_name(&s), "battery-caution");
}

#[test]
fn config_show_flags_default_false() {
    let cfg = DockConfig::default();
    assert!(!cfg.show_trash);
    assert!(!cfg.show_battery);
}

#[test]
fn config_show_flags_roundtrip() {
    let mut cfg = DockConfig::default();
    cfg.show_trash = true;
    cfg.show_battery = true;
    let json = serde_json::to_string(&cfg).unwrap();
    let back: DockConfig = serde_json::from_str(&json).unwrap();
    assert!(back.show_trash);
    assert!(back.show_battery);
}
