use crate::config::DockConfig;
use crate::theme::PlankTheme;
use crate::DockPosition;

#[derive(Debug, Clone)]
pub struct FrameItem {
    pub icon: String,
    pub is_separator: bool,
    pub is_folder: bool,
    pub running: bool,
    pub center_along: f64,
    pub scale: f64,
    pub lift_offset: f64,
    /// Индекс в config.items (для drag/drop и папок)
    pub source_index: usize,
    /// Тип docklet'а ("trash" / "battery" / "") — для специальной отрисовки.
    pub docklet: String,
}

#[derive(Debug, Clone)]
pub struct DockFrame {
    pub position: DockPosition,
    pub base_icon_size: f64,
    pub dock_length: f64,
    pub dock_thickness: f64,
    pub items: Vec<FrameItem>,
}

/// `preview_insert_at` — если Some, вставляет "щель" перед этим индексом
/// (для анимации раздвигания при внешнем дропе).
pub fn compute_frame(
    config: &DockConfig,
    theme: &PlankTheme,
    pointer_along: Option<f64>,
    zoom_strength: f64,
    preview_insert_at: Option<usize>,
) -> DockFrame {
    let base_size = config.icon_size.clamp(16.0, 128.0);
    let spacing = (base_size * 0.16).max(6.0);
    let max_extra = if config.zoom_enabled {
        ((config.max_zoom_scale.max(1.0) - 1.0) * zoom_strength.clamp(0.0, 1.0)) * base_size
    } else {
        0.0
    };
    let sigma = (base_size * 1.35).max(36.0);

    let mut cursor = theme.padding;
    let mut items = Vec::with_capacity(config.items.len() + 1);
    let mut max_scale_seen = 1.0_f64;

    for (idx, item) in config.items.iter().enumerate() {
        // Щель для preview insert
        if preview_insert_at == Some(idx) {
            cursor += base_size + spacing;
        }

        let item_span = if item.is_separator {
            12.0
        } else {
            base_size
        };
        let base_center = cursor + item_span * 0.5;

        let zoom_factor = if !item.is_separator && max_extra > 0.0 {
            if let Some(px) = pointer_along {
                let dist = (base_center - px).abs();
                (-(dist * dist) / (2.0 * sigma * sigma)).exp()
            } else {
                0.0
            }
        } else {
            0.0
        };

        let extra_px = max_extra * zoom_factor;
        let scale = 1.0 + (extra_px / base_size.max(1.0));
        if scale > max_scale_seen {
            max_scale_seen = scale;
        }

        let lift_offset = extra_px * 0.55;
        let effective_span = item_span + extra_px;
        let center_along = cursor + effective_span * 0.5;
        cursor += effective_span + spacing;

        items.push(FrameItem {
            icon: item.icon.clone(),
            is_separator: item.is_separator,
            is_folder: item.is_folder,
            running: item.running,
            center_along,
            scale,
            lift_offset,
            source_index: idx,
            docklet: item.docklet.clone(),
        });
    }

    // Щель в конец
    if preview_insert_at == Some(config.items.len()) {
        cursor += base_size + spacing;
    }

    if !items.is_empty() {
        cursor = cursor - spacing + theme.padding;
    } else {
        cursor = theme.padding * 2.0 + base_size;
    }

    let dock_thickness = base_size + theme.padding * 2.0 + theme.indicator_size + 4.0;

    DockFrame {
        position: config.position,
        base_icon_size: base_size,
        dock_length: cursor.max(base_size + theme.padding * 2.0),
        dock_thickness,
        items,
    }
}
