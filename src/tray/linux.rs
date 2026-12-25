//! Linux: a StatusNotifierItem over D-Bus (ksni), which KDE, LXQt, XFCE,
//! Waybar and GNOME with the AppIndicator extension show, without GTK. The
//! main thread just waits on the channel.

use std::sync::mpsc::Receiver;

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use ksni::MenuItem;

use super::{icon_rgba, post, App, Doing, Item, Main};

pub fn init() {}

pub fn wake() {}

pub fn run_loop(mut app: App, rx: Receiver<Main>) {
    for m in rx.iter() {
        if !app.handle(m) {
            break;
        }
    }
}

/// A plain copy of the menu, so the D-Bus thread can rebuild it.
#[derive(Clone)]
enum Entry {
    Action(String, String, bool),
    Check(String, String, bool, bool),
    Separator,
    Sub(String, Vec<Entry>),
}

fn copy(items: &[Item]) -> Vec<Entry> {
    items
        .iter()
        .map(|i| match i {
            Item::Action { id, label, enabled } => Entry::Action(id.clone(), label.clone(), *enabled),
            Item::Check { id, label, enabled, checked } => Entry::Check(id.clone(), label.clone(), *enabled, *checked),
            Item::Separator => Entry::Separator,
            Item::Sub { label, items } => Entry::Sub(label.clone(), copy(items)),
        })
        .collect()
}

struct Sni {
    menu: Vec<Entry>,
    tip: String,
    doing: Doing,
}

/// SNI labels treat `_` as the access-key marker.
fn label(s: &str) -> String {
    s.replace('_', "__")
}

fn items(entries: &[Entry]) -> Vec<MenuItem<Sni>> {
    entries
        .iter()
        .map(|e| match e {
            Entry::Action(id, l, enabled) => {
                let id = id.clone();
                StandardItem {
                    label: label(l),
                    enabled: *enabled,
                    activate: Box::new(move |_: &mut Sni| post(Main::Menu(id.clone()))),
                    ..Default::default()
                }
                .into()
            }
            Entry::Check(id, l, enabled, checked) => {
                let id = id.clone();
                CheckmarkItem {
                    label: label(l),
                    enabled: *enabled,
                    checked: *checked,
                    activate: Box::new(move |_: &mut Sni| post(Main::Menu(id.clone()))),
                    ..Default::default()
                }
                .into()
            }
            Entry::Separator => MenuItem::Separator,
            Entry::Sub(l, sub) => SubMenu { label: label(l), submenu: items(sub), ..Default::default() }.into(),
        })
        .collect()
}

impl ksni::Tray for Sni {
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        "hasty".into()
    }

    fn title(&self) -> String {
        "hasty".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let (px, n) = icon_rgba(self.doing);
        // RGBA to ARGB, network byte order.
        let data = px.chunks_exact(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
        vec![ksni::Icon { width: n as i32, height: n as i32, data }]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: self.tip.clone(), ..Default::default() }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        items(&self.menu)
    }
}

pub struct Tray(Handle<Sni>);

impl Tray {
    pub fn new(menu: &[Item], tip: &str) -> Option<Tray> {
        Sni { menu: copy(menu), tip: tip.into(), doing: Doing::Nothing }
            .spawn()
            .map_err(|e| crate::log!("tray icon: {e} (is a StatusNotifierItem host running?)"))
            .ok()
            .map(Tray)
    }

    pub fn set(&mut self, menu: &[Item], tip: &str, doing: Doing) {
        let (menu, tip) = (copy(menu), tip.to_string());
        self.0.update(move |s| {
            s.menu = menu;
            s.tip = tip;
            s.doing = doing;
        });
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}
