use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use tokio::{sync::watch, task::JoinHandle};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use zbus::zvariant::{ObjectPath, Value};
use zbus::{Connection, Proxy, fdo, interface};

use super::{Action, Events, OPEN, QUIT, TITLE};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";
const MENU: ObjectPath<'static> = ObjectPath::from_static_str_unchecked("/MenuBar");

pub(super) struct Platform {
    unread: watch::Sender<bool>,
    ready: Arc<AtomicBool>,
    can_hide_window: bool,
    task: JoinHandle<()>,
}

impl Platform {
    pub(super) fn new(events: Events, cc: &eframe::CreationContext<'_>) -> Option<Self> {
        // shortcut: winit can't change visibility on native Wayland, enable
        // hiding there when the window backend can unmap and show it again.
        let can_hide_window = cc.window_handle().is_ok_and(|window| {
            matches!(
                window.as_raw(),
                RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)
            )
        });
        let (unread, rx) = watch::channel(false);
        let ready = Arc::new(AtomicBool::new(false));
        let registered = ready.clone();
        let task = tokio::spawn(async move {
            if let Ok(Ok(conn)) = tokio::time::timeout(
                Duration::from_secs(2),
                register(Arc::new(events), rx.clone()),
            )
            .await
            {
                registered.store(true, Ordering::Relaxed);
                let _ = publish_icons(&conn, rx).await;
            }
        });
        Some(Self {
            unread,
            ready,
            can_hide_window,
            task,
        })
    }

    pub(super) fn can_hide(&self) -> bool {
        self.can_hide_window && self.ready.load(Ordering::Relaxed) && !self.task.is_finished()
    }

    pub(super) fn show(&mut self, unread: bool) {
        self.unread.send_if_modified(|current| {
            let changed = *current != unread;
            *current = unread;
            changed
        });
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn register(events: Arc<Events>, unread: watch::Receiver<bool>) -> zbus::Result<Connection> {
    let conn = Connection::session().await?;
    if !fdo::DBusProxy::new(&conn)
        .await?
        .name_has_owner(WATCHER.try_into()?)
        .await?
    {
        return Err(zbus::Error::Failure("no tray watcher".into()));
    }
    let icons = [pixmap(false), pixmap(true)];
    conn.object_server()
        .at(
            ITEM,
            Item {
                events: events.clone(),
                icons,
                unread,
            },
        )
        .await?;
    conn.object_server().at(MENU, Menu(events)).await?;
    let watcher = Proxy::new(&conn, WATCHER, "/StatusNotifierWatcher", WATCHER).await?;
    watcher
        .call::<_, _, ()>("RegisterStatusNotifierItem", &(ITEM,))
        .await?;
    drop(watcher);
    Ok(conn)
}

async fn publish_icons(conn: &Connection, mut unread: watch::Receiver<bool>) -> zbus::Result<()> {
    let item = conn.object_server().interface::<_, Item>(ITEM).await?;
    while unread.changed().await.is_ok() {
        Item::new_icon(item.signal_emitter()).await?;
    }
    Ok(())
}

type Pixmap = (i32, i32, Vec<u8>);

fn pixmap(unread: bool) -> Pixmap {
    let mut icon = super::icon(unread);
    for pixel in icon.rgba.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1); // D-Bus expects ARGB in network byte order.
    }
    (icon.width as i32, icon.height as i32, icon.rgba)
}

struct Item {
    events: Arc<Events>,
    icons: [Pixmap; 2],
    unread: watch::Receiver<bool>,
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "Communications"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "termchat"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        TITLE
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        vec![self.icons[usize::from(*self.unread.borrow())].clone()]
    }

    #[zbus(property, name = "ToolTip")]
    fn tooltip(&self) -> (&str, Vec<Pixmap>, &str, &str) {
        ("", Vec::new(), TITLE, "")
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        MENU
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    fn activate(&self, _x: i32, _y: i32) {
        self.events.send(Action::Open);
    }

    #[zbus(signal)]
    async fn new_icon(ctxt: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;
}

type Properties = HashMap<&'static str, Value<'static>>;
type Layout = (i32, Properties, Vec<Value<'static>>);

const ROOT: i32 = 0;
const OPEN_ID: i32 = 1;
const QUIT_ID: i32 = 2;
const IDS: [i32; 3] = [ROOT, OPEN_ID, QUIT_ID];

struct Menu(Arc<Events>);

#[interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        4
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(out_args("revision", "layout"))]
    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        names: Vec<&str>,
    ) -> fdo::Result<(u32, Layout)> {
        if !IDS.contains(&parent_id) {
            return Err(fdo::Error::InvalidArgs("unknown menu item".into()));
        }
        let children = if parent_id == ROOT && (recursion_depth == -1 || recursion_depth > 0) {
            [OPEN_ID, QUIT_ID]
                .into_iter()
                .map(|id| {
                    let child: Layout = (id, properties(id, &names), Vec::new());
                    Value::new(child)
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok((1, (parent_id, properties(parent_id, &names), children)))
    }

    fn get_group_properties(&self, ids: Vec<i32>, names: Vec<&str>) -> Vec<(i32, Properties)> {
        let ids = if ids.is_empty() { &IDS[..] } else { &ids };
        ids.iter()
            .copied()
            .filter(|id| IDS.contains(id))
            .map(|id| (id, properties(id, &names)))
            .collect()
    }

    fn get_property(&self, id: i32, name: &str) -> fdo::Result<Value<'static>> {
        properties(id, &[name])
            .remove(name)
            .ok_or_else(|| fdo::Error::InvalidArgs("unknown menu property".into()))
    }

    fn event(&self, id: i32, event_id: &str, _data: Value<'_>, _timestamp: u32) {
        if event_id == "clicked" {
            match id {
                OPEN_ID => self.0.send(Action::Open),
                QUIT_ID => self.0.send(Action::Quit),
                _ => {}
            }
        }
    }

    fn event_group(&self, events: Vec<(i32, &str, Value<'_>, u32)>) -> Vec<i32> {
        events
            .into_iter()
            .filter_map(|(id, event_id, data, timestamp)| {
                if !IDS.contains(&id) {
                    return Some(id);
                }
                self.event(id, event_id, data, timestamp);
                None
            })
            .collect()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    #[zbus(out_args("updates_needed", "id_errors"))]
    fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (
            Vec::new(),
            ids.into_iter().filter(|id| !IDS.contains(id)).collect(),
        )
    }
}

fn properties(id: i32, names: &[&str]) -> Properties {
    let (key, value) = match id {
        ROOT => ("children-display", "submenu"),
        OPEN_ID => ("label", OPEN),
        QUIT_ID => ("label", QUIT),
        _ => return HashMap::new(),
    };
    if names.is_empty() || names.contains(&key) {
        HashMap::from([(key, Value::new(value))])
    } else {
        HashMap::new()
    }
}
