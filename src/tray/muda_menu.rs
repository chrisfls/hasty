//! Windows and macOS: the tray icon and its menu through tray-icon (muda).

use std::sync::Once;

use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use super::{icon_rgba, post, Doing, Item, Main};

pub struct Tray(TrayIcon);

fn entries(items: &[Item]) -> Vec<Box<dyn IsMenuItem>> {
    items
        .iter()
        .map(|i| -> Box<dyn IsMenuItem> {
            match i {
                Item::Action { id, label, enabled } => Box::new(MenuItem::with_id(id.as_str(), label, *enabled, None)),
                Item::Check { id, label, enabled, checked } => {
                    Box::new(CheckMenuItem::with_id(id.as_str(), label, *enabled, *checked, None))
                }
                Item::Separator => Box::new(PredefinedMenuItem::separator()),
                Item::Sub { label, items } => {
                    let sub = Submenu::new(label, true);
                    for e in entries(items) {
                        let _ = sub.append(e.as_ref());
                    }
                    Box::new(sub)
                }
            }
        })
        .collect()
}

fn menu(items: &[Item]) -> Menu {
    let m = Menu::new();
    for e in entries(items) {
        let _ = m.append(e.as_ref());
    }
    m
}

impl Tray {
    pub fn new(items: &[Item], tip: &str) -> Option<Tray> {
        static HANDLER: Once = Once::new();
        HANDLER.call_once(|| MenuEvent::set_event_handler(Some(|e: MenuEvent| post(Main::Menu(e.id.0)))));
        let (px, n) = icon_rgba(Doing::Nothing);
        TrayIconBuilder::new()
            .with_icon(Icon::from_rgba(px, n, n).unwrap())
            .with_tooltip(tip)
            .with_menu(Box::new(menu(items)))
            .build()
            .map_err(|e| crate::log!("tray icon: {e}"))
            .ok()
            .map(Tray)
    }

    pub fn set(&mut self, items: &[Item], tip: &str, doing: Doing) {
        let (px, n) = icon_rgba(doing);
        let _ = self.0.set_icon(Icon::from_rgba(px, n, n).ok());
        self.0.set_menu(Some(Box::new(menu(items))));
        let _ = self.0.set_tooltip(Some(tip));
    }
}
