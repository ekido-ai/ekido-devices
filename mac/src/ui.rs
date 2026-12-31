//! The window: what this Mac is doing, what it earned, start and pause. It follows `android/DESIGN.md`: ink and paper at rest, all saffron while
//! the Mac works, and one thing on the screen that is bigger than the rest.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Div, Entity, FontWeight, Global, Image, ImageFormat, KeyBinding, Menu,
    MenuItem, OsAction, SharedString, Stateful, TitlebarOptions, Window, WindowBounds,
    WindowOptions, actions, div, img, prelude::*, px, relative, rgb, size,
};

use crate::bulk::BulkSnapshot;
use crate::i18n::{self, say, tr};
use crate::input::{self, TextInput};
use crate::theme::{self, Palette};
use crate::worker::Worker;

const LOGO: &[u8] = include_bytes!("../../windows/assets/logo.svg");

actions!(ekido, [Quit, CloseWindow]);

pub fn run(worker: Arc<Worker>) {
    i18n::load(worker.dir());
    theme::load(worker.dir());
    std::thread::spawn({
        let worker = Arc::clone(&worker);
        move || worker.run_until_quit()
    });

    let app = gpui_platform::application();
    app.on_reopen({
        let worker = Arc::clone(&worker);
        move |cx| open(&worker, cx)
    });
    app.run(move |cx| {
        bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &CloseWindow, cx| {
            if let Some(window) = cx.active_window() {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
        });
        cx.set_menus([
            Menu::new("Ekido").items([
                MenuItem::action("Close Window", CloseWindow),
                MenuItem::separator(),
                MenuItem::action("Quit Ekido", Quit),
            ]),
            Menu::new("Edit").items([
                MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
                MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
                MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
            ]),
        ]);
        // However the app is quit, the piece in hand goes back first.
        cx.on_app_quit({
            let worker = Arc::clone(&worker);
            move |_| {
                worker.quit();
                async {}
            }
        })
        .detach();
        let font = load_font(cx);
        cx.set_global(font);
        open(&worker, cx);
    });
}

fn bind_keys(cx: &mut App) {
    input::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-a", input::SelectAll, Some("TextInput")),
        KeyBinding::new("cmd-c", input::Copy, Some("TextInput")),
        KeyBinding::new("cmd-v", input::Paste, Some("TextInput")),
        KeyBinding::new("cmd-x", input::Cut, Some("TextInput")),
    ]);
}

/// The name of the typeface.
struct Font(SharedString);
impl Global for Font {}

/// Satoshi, from inside the app, or from `fonts/` in a debug build. Its licence keeps it out of the repository, so without `get-fonts.sh`
/// the window uses the system's typeface.
fn load_font(cx: &App) -> Font {
    let inside = std::env::current_exe()
        .ok()
        .and_then(|program| Some(program.parent()?.join("../Resources")));
    let beside = cfg!(debug_assertions).then(|| PathBuf::from("fonts"));
    for folder in inside.into_iter().chain(beside) {
        let weights: Vec<_> = ["Satoshi-Regular.otf", "Satoshi-Medium.otf"]
            .iter()
            .filter_map(|file| std::fs::read(folder.join(file)).ok().map(Cow::Owned))
            .collect();
        if weights.len() == 2 && cx.text_system().add_fonts(weights).is_ok() {
            return Font("Satoshi".into());
        }
    }
    Font(".SystemUIFont".into())
}

/// Opens the window, or brings it to the front. Closing it doesn't stop the work, so it can be opened again from the Dock.
fn open(worker: &Arc<Worker>, cx: &mut App) {
    cx.activate(true);
    if !cx.windows().is_empty() {
        return;
    }
    let worker = Arc::clone(worker);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(420.), px(580.)),
            cx,
        ))),
        window_min_size: Some(size(px(380.), px(520.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Ekido".into()),
            appears_transparent: true, // the saffron reaches the top
            ..Default::default()
        }),
        ..Default::default()
    };
    cx.open_window(options, move |_, cx| {
        cx.new(|cx| EkidoWindow::new(worker, cx))
    })
    .detach_and_log_err(cx);
}

struct EkidoWindow {
    worker: Arc<Worker>,
    shown: BulkSnapshot,
    invite: Entity<TextInput>,
    joining: bool,
    refused: Option<String>,
    logo: Arc<Image>,
    font: SharedString,
}

impl EkidoWindow {
    fn new(worker: Arc<Worker>, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let look = this.update(cx, |this, cx| {
                    let shown = this.worker.snapshot();
                    if shown != this.shown {
                        this.shown = shown;
                        cx.notify();
                    }
                });
                if look.is_err() {
                    break; // the window was closed
                }
            }
        })
        .detach();
        Self {
            shown: worker.snapshot(),
            worker,
            invite: cx.new(|cx| TextInput::new("Invite code", cx)),
            joining: false,
            refused: None,
            logo: Arc::new(Image::from_bytes(ImageFormat::Svg, LOGO.to_vec())),
            font: cx.global::<Font>().0.clone(),
        }
    }

    fn working(&self) -> bool {
        self.shown.active_label.is_some() && !self.shown.paused
    }

    fn join(&mut self, cx: &mut Context<Self>) {
        if self.joining {
            return;
        }
        self.joining = true;
        self.refused = None;
        let (worker, invite) = (Arc::clone(&self.worker), self.invite.read(cx).text());
        cx.spawn(async move |this, cx| {
            let joined = cx
                .background_executor()
                .spawn(async move { worker.join(&invite) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.joining = false;
                this.refused = joined.err();
                this.shown = this.worker.snapshot();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn header(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        row()
            .justify_between()
            .child(
                row()
                    .gap(px(9.))
                    .child(img(Arc::clone(&self.logo)).size(px(26.)))
                    .child(medium(17.).child("Ekido"))
                    .child(
                        medium(10.)
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(p.border))
                            .text_color(rgb(p.muted))
                            .child(tr("TEST NETWORK")),
                    ),
            )
            .child(
                row()
                    .gap(px(2.))
                    .child(
                        quiet(p, "theme", tr(if theme::dark() { "Light" } else { "Dark" }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                theme::toggle(this.worker.dir());
                                cx.notify();
                            })),
                    )
                    .child(
                        quiet(
                            p,
                            "language",
                            if i18n::hindi() {
                                "EN"
                            } else {
                                "हिन्दी"
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            i18n::switch(this.worker.dir());
                            cx.notify();
                        })),
                    ),
            )
    }

    fn joining(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        column()
            .gap(px(16.))
            .child(medium(28.).child(tr("Join with an invite code")))
            .child(div().text_color(rgb(p.muted)).child(tr(
                "Your Mac answers rows for AI runs while it is plugged in, and you earn.",
            )))
            .child(
                div()
                    .debug_selector(|| "invite".to_string())
                    .child(self.invite.clone()),
            )
            .child(
                main_button(
                    p,
                    "join",
                    tr(if self.joining { "Joining…" } else { "Join" }),
                )
                .when(self.joining, |button| button.opacity(0.6))
                .on_click(cx.listener(|this, _, _, cx| this.join(cx))),
            )
    }

    fn earning(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let shown = &self.shown;
        let paused = shown.paused;
        let dot = if self.working() {
            p.text
        } else if paused || shown.status.starts_with("Paused") {
            p.warn
        } else {
            p.good
        };
        let count = |number: Option<u32>| number.unwrap_or(0);
        let (pieces, rows) = (count(shown.total_pieces), count(shown.total_rows));
        let button = if paused {
            main_button(p, "start", tr("Start earning"))
        } else {
            main_button(p, "pause", tr("Pause")).when(!p.working, |button| {
                button.bg(rgb(p.surface)).text_color(rgb(p.text))
            })
        };
        column()
            .gap(px(28.))
            .child(
                column()
                    .gap(px(4.))
                    .min_h(px(50.)) // so the money doesn't jump when a piece starts
                    .child(
                        row()
                            .gap(px(8.))
                            .child(div().size(px(8.)).rounded_full().bg(rgb(dot)))
                            .child(medium(15.).child(tr(&shown.status))),
                    )
                    .children(
                        self.working()
                            .then(|| shown.active_label.clone())
                            .flatten()
                            .map(|label| {
                                div()
                                    .pl(px(16.))
                                    .text_size(px(13.))
                                    .text_color(rgb(p.muted))
                                    .child(label)
                            }),
                    ),
            )
            .child(
                column()
                    .child(
                        medium(64.)
                            .line_height(relative(1.1))
                            .child(shown.today_label()),
                    )
                    .child(div().text_color(rgb(p.muted)).child(format!(
                        "{} {}",
                        tr("Today"),
                        tr("· Test money")
                    ))),
            )
            .child(button.on_click(cx.listener(move |this, _, _, cx| {
                this.worker.set_paused(!paused);
                this.shown = this.worker.snapshot();
                cx.notify();
            })))
            .when(shown.total_milli_paise.is_some(), |column| {
                column.child(
                    row()
                        .justify_between()
                        .pt(px(12.))
                        .border_t_1()
                        .border_color(rgb(p.border))
                        .text_size(px(13.))
                        .child(format!("{} {}", tr("All time"), shown.total_label()))
                        .child(div().text_color(rgb(p.muted)).child(say(
                            format!(
                                "{pieces} piece{} · {rows} rows",
                                if pieces == 1 { "" } else { "s" }
                            ),
                            format!("{pieces} हिस्से · {rows} सवाल"),
                        ))),
                )
            })
    }
}

impl Render for EkidoWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(self.working(), theme::dark());
        let problem = self.refused.as_ref().or(self.shown.error.as_ref());
        let body = if self.shown.joined {
            self.earning(p, cx)
        } else {
            self.joining(p, cx)
        };
        column()
            .size_full()
            .items_center()
            .bg(rgb(p.bg))
            .text_color(rgb(p.text))
            .font_family(self.font.clone())
            .text_size(px(14.))
            .child(
                column()
                    .size_full()
                    .max_w(px(460.))
                    .px(px(24.))
                    .pt(px(40.)) // under the window's three buttons
                    .pb(px(18.))
                    .gap(px(18.))
                    .child(self.header(p, cx))
                    .child(sash(p))
                    .child(body.pt(px(14.)))
                    .children(problem.map(|problem| {
                        div()
                            .p(px(10.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(p.danger))
                            .bg(rgb(p.danger_bg))
                            .text_color(rgb(p.danger))
                            .text_size(px(13.))
                            .child(tr(problem))
                    }))
                    .child(div().flex_1())
                    .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(tr(
                        "Closing this window doesn't stop Ekido. Quit it to stop.",
                    ))),
            )
    }
}

/// The mark's two bands.
fn sash(p: Palette) -> Div {
    let band = |height: f32, width: f32, colour: u32| {
        div()
            .h(px(height))
            .w(relative(width))
            .rounded(px(height / 2.))
            .bg(rgb(colour))
    };
    column()
        .gap(px(4.))
        .child(band(6., 1., p.sash_main))
        .child(band(2., 0.62, p.sash_thin))
}

fn row() -> Div {
    div().flex().items_center()
}

fn column() -> Div {
    div().flex().flex_col()
}

fn medium(size: f32) -> Div {
    div().text_size(px(size)).font_weight(FontWeight::MEDIUM)
}

fn main_button(p: Palette, id: &'static str, label: String) -> Stateful<Div> {
    button(id, label)
        .py(px(12.))
        .text_size(px(15.))
        .bg(rgb(p.btn_primary_bg))
        .text_color(rgb(p.btn_primary_fg))
        .hover(|style| style.opacity(0.92))
}

fn quiet(p: Palette, id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    button(id, label)
        .px(px(8.))
        .py(px(4.))
        .text_size(px(12.))
        .text_color(rgb(p.muted))
        .hover(move |style| style.text_color(rgb(p.text)).bg(rgb(p.surface)))
}

fn button(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    medium(13.)
        .id(id)
        .debug_selector(|| id.to_string())
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .flex()
        .justify_center()
        .rounded(px(10.))
        .cursor_pointer()
        .active(|style| style.opacity(0.82))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ClipboardItem, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext};
    use std::time::Instant;

    /// Draws the worker's window without a screen and says whether it is saffron. `EKIDO_PICTURES=<folder>` keeps the picture, to look at it.
    fn draw(worker: &Arc<Worker>, name: &str) -> bool {
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(gpui_platform_apple::AppleTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            let font = load_font(cx);
            cx.set_global(font);
        });
        let window = cx
            .open_window(size(px(420.), px(580.)), |_, cx| {
                cx.new(|cx| EkidoWindow::new(Arc::clone(worker), cx))
            })
            .unwrap();
        for _ in 0..3 {
            cx.run_until_parked(); // the logo is read in the background
            cx.update_window(window.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .unwrap();
        }
        let picture = cx.capture_screenshot(window.into()).unwrap();
        if let Some(folder) = std::env::var_os("EKIDO_PICTURES") {
            let file = PathBuf::from(folder).join(format!("{name}.png"));
            picture.save(file).unwrap();
        }
        picture.get_pixel(4, 4).0 == [0xfe, 0x50, 0x00, 0xff]
    }

    fn empty_folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ekido-mac-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_whole_window_is_saffron_only_while_the_mac_works() {
        let dir = empty_folder("window");
        let worker = Arc::new(Worker::new(dir.clone(), false));
        let new = worker.snapshot();
        let earned = BulkSnapshot {
            joined: true,
            today_milli_paise: Some(12_000),
            total_milli_paise: Some(346_500),
            total_pieces: Some(87),
            total_rows: Some(1_386),
            ..Default::default()
        };
        let paused = BulkSnapshot {
            paused: true,
            status: "Ready to start earning".to_string(),
            ..earned.clone()
        };
        let working = BulkSnapshot {
            status: "Answering".to_string(),
            active_label: Some("Writing product descriptions".to_string()),
            ..earned.clone()
        };
        let unplugged = BulkSnapshot {
            status: "Paused — unplugged".to_string(),
            error: Some("Could not reach bulk server.".to_string()),
            ..earned
        };
        for (colours, language) in [("light", "en"), ("dark", "hi")] {
            std::fs::write(dir.join("theme"), colours).unwrap();
            std::fs::write(dir.join("language"), language).unwrap();
            theme::load(&dir);
            i18n::load(&dir);
            for (name, shown, saffron) in [
                ("new", &new, false),
                ("paused", &paused, false),
                ("working", &working, true),
                ("unplugged", &unplugged, false),
            ] {
                worker.pretend(shown.clone());
                assert_eq!(
                    draw(&worker, &format!("{name}-{colours}")),
                    saffron,
                    "{name}"
                );
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        cx.run_until_parked();
        let at = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("there is no \"{id}\""))
            .center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    }

    fn wait_for(worker: &Worker, what: &str, done: impl Fn(&BulkSnapshot) -> bool) {
        let started = Instant::now();
        while !done(&worker.snapshot()) {
            assert!(started.elapsed() < Duration::from_secs(60), "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Everything an owner does, with real answers: join, start, earn, pause and quit. Beside it, from `mac/`:
    ///   node ../fake/phones.mjs prompts.json model.gguf        with 64 prompts or more
    ///   EKIDO_DEVICES_URL=http://127.0.0.1:8030 EKIDO_ENGINE_BIN=engine/build/ekido-engine cargo test -- --ignored an_owner
    #[gpui::test]
    #[ignore = "needs fake/phones.mjs on 127.0.0.1:8030 and the built engine"]
    fn an_owner_joins_earns_pauses_and_quits(cx: &mut TestAppContext) {
        assert_ne!(crate::bulk::server_url(), crate::bulk::DEFAULT_SERVER_URL);
        let dir = empty_folder("owner");
        let worker = Arc::new(Worker::new(dir.clone(), true).plugged_in());
        let working = std::thread::spawn({
            let worker = Arc::clone(&worker);
            move || worker.run_until_quit()
        });
        cx.update(|cx| {
            bind_keys(cx);
            cx.set_global(Font(".SystemUIFont".into()));
            cx.write_to_clipboard(ClipboardItem::new_string("test-invite".to_string()));
        });
        let (_, cx) = cx.add_window_view(|_, cx| EkidoWindow::new(Arc::clone(&worker), cx));

        click(cx, "invite");
        cx.simulate_keystrokes("cmd-v");
        click(cx, "join");
        assert!(worker.snapshot().joined);
        draw(&worker, "owner-1-joined");

        click(cx, "start");
        wait_for(&worker, "the first piece", |now| now.status == "Answering");
        assert!(draw(&worker, "owner-2-working"));
        wait_for(&worker, "money for it", |now| now.total_pieces == Some(1));
        assert!(
            draw(&worker, "owner-3-earned"),
            "it doesn't flash between pieces"
        );

        wait_for(&worker, "the second piece", |now| now.status == "Answering");
        cx.executor().advance_clock(Duration::from_secs(1)); // the window looks at the worker again
        click(cx, "pause");
        let paused = Instant::now();
        wait_for(&worker, "giving it back", |now| now.active_label.is_none());
        println!(
            "gave the piece back {} ms after Pause",
            paused.elapsed().as_millis()
        );
        assert!(!draw(&worker, "owner-4-paused"));

        click(cx, "start");
        wait_for(&worker, "a third piece", |now| now.status == "Answering");
        let quitting = Instant::now();
        worker.quit();
        println!("quit after {} ms", quitting.elapsed().as_millis());
        assert!(working.is_finished() || quitting.elapsed() < Duration::from_secs(5));
        working.join().unwrap();
        assert_eq!(worker.snapshot().active_label, None);
        let key = std::fs::read(dir.join("device-key.bin")).unwrap();
        crate::platform::dpapi::forget(&key);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
