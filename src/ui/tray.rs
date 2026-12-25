use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

const TRAY_RGBA: &[u8] = include_bytes!("../../assets/icons/tray_32.rgba");

pub struct TrayHandles {
    pub _tray: TrayIcon,
    pub id_open: tray_icon::menu::MenuId,
    pub id_pause: tray_icon::menu::MenuId,
    pub id_stop: tray_icon::menu::MenuId,
    pub id_quit: tray_icon::menu::MenuId,
}

pub fn create_tray() -> Result<TrayHandles, String> {
    let icon = Icon::from_rgba(TRAY_RGBA.to_vec(), 32, 32)
        .map_err(|e| format!("Tray icon load failed: {e}"))?;

    let menu = Menu::new();
    let item_open = MenuItem::new("Buka ALTWALL", true, None);
    let item_pause = MenuItem::new("Jeda / Lanjut", true, None);
    let item_stop = MenuItem::new("Matikan Wallpaper", true, None);
    let item_quit = MenuItem::new("Keluar", true, None);

    let id_open = item_open.id().clone();
    let id_pause = item_pause.id().clone();
    let id_stop = item_stop.id().clone();
    let id_quit = item_quit.id().clone();

    let _ = menu.append(&item_open);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_pause);
    let _ = menu.append(&item_stop);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_quit);

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("ALTWALL")
        .with_icon(icon)
        .build()
        .map_err(|e| format!("Tray build failed: {e}"))?;

    Ok(TrayHandles {
        _tray: tray,
        id_open,
        id_pause,
        id_stop,
        id_quit,
    })
}
