//! The window, drawn by GPUI in Ekido's "Kesari Ink" look (the tokens of ekido-web).

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Div, ElementId, Entity, FontWeight, Image, ImageFormat, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, ScrollHandle, SharedString, Stateful, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, img, linear_color_stop, linear_gradient, prelude::*,
    px, rgb, size,
};
use gpui_platform::application;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::core::{AppContext, SettingsPatch};
use crate::i18n::{self, tr};
use crate::input::{self, TextInput};
use crate::pages::{Hub, Page};
use crate::platform::Client;
use crate::shell;
use crate::state::{PauseReason, Snapshot, State};

pub const INK: u32 = 0x131e29;
pub const INK_2: u32 = 0x4a5661;
pub const MUTED: u32 = 0x66717b;
pub const PAPER: u32 = 0xffffff;
pub const SURFACE_2: u32 = 0xf6f1e9;
pub const SURFACE_3: u32 = 0xede6db;
pub const LINE: u32 = 0xececea;
pub const LINE_STRONG: u32 = 0xddd4c6;
pub const ACCENT: u32 = 0xfe5000;
pub const ACCENT_SOFT: u32 = 0xffede4;
pub const ACCENT_TEXT: u32 = 0xb83a00;
pub const GOOD: u32 = 0x16a34a;
pub const WARN: u32 = 0xf59e0b;
pub const DANGER: u32 = 0xb91c1c;
pub const DANGER_SOFT: u32 = 0xfef2f2;

const LOGO: &[u8] = include_bytes!("../assets/logo.svg");

/// The settings form's boxes, in the order they are shown.
struct Form {
    name: Entity<TextInput>,
    price: Entity<TextInput>,
    delay: Entity<TextInput>,
    coordinator: Entity<TextInput>,
    games: Entity<TextInput>,
}

struct Ekido {
    ctx: AppContext,
    hub: Entity<Hub>,
    /// Which customer screen is open; `None` is the earning screen.
    page: Option<Page>,
    snap: Snapshot,
    logo: Arc<Image>,
    form: Form,
    settings_open: bool,
    log_open: bool,
    /// Why the last click failed, set by the thread that did the work.
    failure: Arc<Mutex<Option<String>>>,
    shown_failure: Option<String>,
    scroll: ScrollHandle,
    /// The scrollbar is being pulled.
    dragging: bool,
    /// How far the page could scroll when it was last drawn.
    drawn_max: f32,
    feedback: Option<&'static str>,
}

pub fn run(ctx: AppContext) {
    i18n::load(&ctx.paths.data_dir);
    application().run(move |cx: &mut App| {
        input::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(436.), px(700.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Ekido".into()),
                ..Default::default()
            }),
            window_min_size: Some(size(px(436.), px(520.))),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            if let Ok(handle) = HasWindowHandle::window_handle(window)
                && let RawWindowHandle::Win32(win32) = handle.as_raw()
            {
                shell::remember_main_window(win32.hwnd.get());
            }
            // Closing hides to the tray, so work carries on.
            window.on_window_should_close(cx, |_, _| {
                shell::hide_main_window();
                false
            });
            cx.new(|cx| Ekido::new(ctx, cx))
        });
        opened.detach_and_log_err(cx);
        cx.activate(true);
    });
}

impl Ekido {
    fn new(ctx: AppContext, cx: &mut Context<Self>) -> Self {
        let mut field = |hint: &'static str| cx.new(|cx| TextInput::new(hint, cx));
        let form = Form {
            name: field("Gaming PC"),
            price: field("0.002"),
            delay: field("15"),
            coordinator: field("wss://…"),
            games: field("mygame.exe, launcher.exe"),
        };

        // Looks twice a second and redraws only when something changed: an idle app draws nothing.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let alive = this.update(cx, |this, cx| this.poll(cx));
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        let data_dir = ctx.paths.data_dir.clone();
        let hub = cx.new(|cx| Hub::new(Client::new(data_dir), cx));
        // The hub can move itself to another screen (a paid job opens under Models).
        cx.observe(&hub, |this, hub, cx| {
            if this.page.is_some() {
                this.page = Some(hub.read(cx).page);
            }
            cx.notify();
        })
        .detach();

        Self {
            snap: ctx.snapshot(),
            ctx,
            hub,
            page: None,
            logo: Arc::new(Image::from_bytes(ImageFormat::Svg, LOGO.to_vec())),
            form,
            settings_open: false,
            log_open: false,
            failure: Arc::default(),
            shown_failure: None,
            scroll: ScrollHandle::new(),
            dragging: false,
            drawn_max: 0.,
            feedback: None,
        }
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let snap = self.ctx.snapshot();
        let failure = self
            .failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let resized = f32::from(self.scroll.max_offset().y) != self.drawn_max;
        if resized || snap != self.snap || failure != self.shown_failure {
            self.snap = snap;
            self.shown_failure = failure;
            cx.notify();
        }
    }

    /// Runs work off the window's thread, so a click never freezes it.
    fn background(&mut self, work: impl FnOnce(AppContext) -> Result<(), String> + Send + 'static) {
        let ctx = self.ctx.clone();
        let failure = Arc::clone(&self.failure);
        *failure.lock().unwrap_or_else(|e| e.into_inner()) = None;
        thread::spawn(move || {
            if let Err(err) = work(ctx) {
                *failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
            }
        });
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        self.feedback = None;
        if self.settings_open {
            let s = self.snap.settings.clone();
            let games = s.extra_games.join(", ");
            let delay = s.resume_delay_secs.to_string();
            for (field, value) in [
                (&self.form.name, &s.provider_name),
                (&self.form.price, &s.price_per_step),
                (&self.form.delay, &delay),
                (&self.form.coordinator, &s.coordinator_url),
                (&self.form.games, &games),
            ] {
                field.update(cx, |input, cx| input.set(value, cx));
            }
        }
        cx.notify();
    }

    fn save_settings(&mut self, cx: &mut Context<Self>) {
        let text = |field: &Entity<TextInput>| field.read(cx).text();
        let patch = SettingsPatch {
            provider_name: text(&self.form.name),
            price_per_step: text(&self.form.price),
            resume_delay_secs: text(&self.form.delay).trim().parse().unwrap_or(15),
            coordinator_url: text(&self.form.coordinator),
            pause_for_games: self.snap.settings.pause_for_games,
            extra_games: text(&self.form.games)
                .split(',')
                .map(str::to_string)
                .collect(),
        };
        let running = matches!(self.snap.state, State::Ready | State::Working);
        let result = self.ctx.save_settings(patch);
        self.feedback = result.is_ok().then_some(if running {
            "Saved. Pause and start again to use a new name, price or address."
        } else {
            "Saved."
        });
        *self.failure.lock().unwrap_or_else(|e| e.into_inner()) = result.err();
        self.poll(cx);
        cx.notify();
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(img(self.logo.clone()).size(px(28.)))
                    .child(
                        div()
                            .text_size(px(19.))
                            .font_weight(FontWeight::BOLD)
                            .child("Ekido"),
                    )
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(WARN))
                            .bg(rgb(SURFACE_2))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .child(SharedString::from(tr("TEST NETWORK"))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .child(
                        link(
                            "language",
                            if i18n::hindi() {
                                "English"
                            } else {
                                "हिन्दी"
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            i18n::switch(&this.ctx.paths.data_dir);
                            this.hub.update(cx, |_, cx| cx.notify());
                            cx.notify();
                        })),
                    )
                    .child(
                        link("settings", "Settings").on_click(cx.listener(|this, _, _, cx| {
                            // Settings live on the earning screen: go there first.
                            if this.page.take().is_some() {
                                this.settings_open = false;
                            }
                            this.open_settings(cx);
                        })),
                    ),
            )
    }

    fn status(&self, cx: &mut Context<Self>) -> Div {
        let snap = &self.snap;
        let (word, mark, color) = match snap.state {
            State::NotInstalled => ("Not set up yet", "○", MUTED),
            State::Installing => ("Setting up", "…", ACCENT),
            State::Ready => ("Ready", "✓", GOOD),
            State::Working => ("Working", "▶", ACCENT),
            State::Paused => ("Paused", "Ⅱ", WARN),
            State::Error => ("Needs attention", "!", DANGER),
        };
        let gaming = snap.state == State::Paused && snap.pause_reason == Some(PauseReason::Gaming);
        let (label, quiet) = match snap.state {
            State::NotInstalled => ("Install Ekido", false),
            State::Installing => ("Installing…", false),
            State::Ready | State::Working => ("Pause", true),
            State::Paused if gaming => ("Pause manually", true),
            State::Error if snap.kit_installed => ("Retry", false),
            State::Error => ("Retry install", false),
            State::Paused => ("Start earning", false),
        };
        let installing = snap.state == State::Installing;
        let error = self.shown_failure.clone().or_else(|| snap.error.clone());

        card()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(24.))
                            .rounded_full()
                            .border_2()
                            .border_color(rgb(color))
                            .text_color(rgb(color))
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(mark),
                    )
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(FontWeight::BOLD)
                            .child(SharedString::from(tr(word))),
                    ),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_color(rgb(INK_2))
                    .child(SharedString::from(tr(&snap.detail))),
            )
            .when(installing, |card| {
                let pct = snap.install_progress.unwrap_or(0).min(100);
                card.child(
                    div()
                        .mt(px(12.))
                        .h(px(8.))
                        .w_full()
                        .rounded_full()
                        .bg(rgb(SURFACE_3))
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(rgb(ACCENT))
                                .w(gpui::relative(f32::from(pct) / 100.)),
                        ),
                )
                .child(
                    div()
                        .mt(px(6.))
                        .text_size(px(12.))
                        .text_color(rgb(INK_2))
                        .child(format!("{pct}%")),
                )
            })
            .when_some(error, |card, error| {
                card.child(
                    div()
                        .mt(px(12.))
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(rgb(DANGER_SOFT))
                        .text_color(rgb(DANGER))
                        .text_size(px(12.5))
                        .child(error),
                )
            })
            .child(
                button("primary", label)
                    .mt(px(16.))
                    .w_full()
                    .py(px(11.))
                    .text_size(px(15.))
                    .map(|b| {
                        if quiet {
                            b.bg(rgb(SURFACE_2))
                                .border_color(rgb(LINE_STRONG))
                                .hover(|s| s.bg(rgb(SURFACE_3)))
                        } else {
                            b.bg(linear_gradient(
                                135.,
                                linear_color_stop(rgb(ACCENT), 0.),
                                linear_color_stop(rgb(0xff7f36), 1.),
                            ))
                            .border_color(rgb(ACCENT))
                            .text_color(rgb(PAPER))
                            .hover(|s| s.opacity(0.92))
                        }
                    })
                    .when(installing, |b| b.opacity(0.5))
                    .on_click(cx.listener(|this, _, _, _| this.background(|ctx| ctx.toggle()))),
            )
    }

    fn earnings(&self, cx: &mut Context<Self>) -> Div {
        let earn = &self.snap.earnings;
        // "unknown" until a check has worked: zero would claim this PC has earned nothing.
        let figure = |label: &'static str, value: &str| {
            let known = earn.last_checked.is_some();
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_color(rgb(INK_2))
                        .child(SharedString::from(tr(label))),
                )
                .child(div().h(px(38.)).flex().items_center().map(|d| {
                    if known {
                        d.font_family("Georgia")
                            .text_size(px(28.))
                            .child(SharedString::from(value.to_string()))
                    } else {
                        d.italic()
                            .text_size(px(18.))
                            .text_color(rgb(MUTED))
                            .child(SharedString::from(tr("unknown")))
                    }
                }))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child(SharedString::from(tr("test USDC"))),
                )
        };
        card()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(title("Earnings"))
                    .child(
                        link("refresh", "Refresh").on_click(cx.listener(|this, _, _, _| {
                            this.background(|ctx| {
                                ctx.refresh_earnings();
                                Ok(())
                            })
                        })),
                    ),
            )
            .child(
                div()
                    .mt(px(8.))
                    .flex()
                    .gap(px(18.))
                    .child(figure("Today", &earn.today_usdc))
                    .child(figure(
                        if earn.partial {
                            "Last 1,000 payouts"
                        } else {
                            "All time"
                        },
                        &earn.total_usdc,
                    )),
            )
            .child(
                div()
                    .mt(px(10.))
                    .pt(px(9.))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .flex()
                    .justify_between()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child(SharedString::from(tr(
                        "Test money on Base Sepolia · no real funds.",
                    )))
                    .children(self.snap.wallet_short.clone()),
            )
            .when_some(earn.error.clone(), |card, error| {
                card.child(
                    div()
                        .mt(px(8.))
                        .p(px(8.))
                        .rounded(px(10.))
                        .bg(rgb(ACCENT_SOFT))
                        .text_color(rgb(ACCENT_TEXT))
                        .text_size(px(12.))
                        .child(error),
                )
            })
    }

    fn gaming(&self, cx: &mut Context<Self>) -> Div {
        let on = self.snap.settings.pause_for_games;
        card()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div().child(title("Pause while gaming")).child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(INK_2))
                        .child(SharedString::from(tr("Pauses for recognised games"))),
                ),
            )
            .child(
                div()
                    .id("game-toggle")
                    .flex_none()
                    .w(px(40.))
                    .h(px(22.))
                    .p(px(3.))
                    .rounded_full()
                    .cursor_pointer()
                    .flex()
                    .bg(rgb(if on { ACCENT } else { LINE_STRONG }))
                    .map(|d| {
                        if on {
                            d.justify_end()
                        } else {
                            d.justify_start()
                        }
                    })
                    .child(div().size(px(16.)).rounded_full().bg(rgb(PAPER)))
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.background(move |ctx| ctx.set_pause_for_games(!on))
                    })),
            )
    }

    fn settings(&self, cx: &mut Context<Self>) -> Div {
        let field = |label: &'static str, input: &Entity<TextInput>| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(INK_2))
                        .child(SharedString::from(tr(label))),
                )
                .child(input.clone())
        };
        card()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(title("Settings"))
            .child(field("Display name", &self.form.name))
            .child(field("Price per step (test USDC)", &self.form.price))
            .child(field("Resume delay (seconds)", &self.form.delay))
            .child(field("Coordinator address", &self.form.coordinator))
            .child(field(
                "Extra games to pause for (comma-separated .exe)",
                &self.form.games,
            ))
            .children(
                self.feedback
                    .map(|text| div().text_size(px(12.)).text_color(rgb(INK_2)).child(text)),
            )
            .child(
                button("save", "Save settings")
                    .py(px(8.))
                    .bg(rgb(SURFACE_2))
                    .border_color(rgb(LINE_STRONG))
                    .hover(|s| s.bg(rgb(SURFACE_3)))
                    .on_click(cx.listener(|this, _, _, cx| this.save_settings(cx))),
            )
    }

    fn activity(&self, always_open: bool, cx: &mut Context<Self>) -> Div {
        let open = always_open || self.log_open;
        let label = if open {
            "▼ Activity log"
        } else {
            "▶ Activity log"
        };
        // The last lines only: the box doesn't scroll on its own.
        let from = self.snap.logs.len().saturating_sub(12);
        let mut lines = self.snap.logs[from..].to_vec();
        if lines.is_empty() {
            lines.push("Nothing yet. What the app does shows up here.".into());
        }
        card()
            .child(link("log", label).on_click(cx.listener(|this, _, _, cx| {
                this.log_open = !this.log_open;
                cx.notify();
            })))
            .when(open, |card| {
                card.child(
                    div()
                        .mt(px(8.))
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(rgb(SURFACE_2))
                        .font_family("Consolas")
                        .text_size(px(11.))
                        .children(lines.into_iter().map(|line| div().child(line))),
                )
            })
    }
}

impl Ekido {
    fn tabs(&self, cx: &mut Context<Self>) -> Div {
        let tabs: [(&'static str, Option<Page>); 5] = [
            ("Earn", None),
            ("Assistant", Some(Page::Assistant)),
            ("Train", Some(Page::Train)),
            ("Models", Some(Page::Models)),
            ("Account", Some(Page::Account)),
        ];
        div()
            .flex()
            .gap(px(4.))
            .children(tabs.into_iter().map(|(name, page)| {
                link(name, name)
                    .when(self.page == page, |d| {
                        d.bg(rgb(ACCENT_SOFT)).text_color(rgb(ACCENT_TEXT))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = page;
                        if let Some(page) = page {
                            this.hub.update(cx, |hub, cx| hub.show(page, cx));
                        }
                        cx.notify();
                    }))
            }))
    }

    fn earn(&mut self, wide: bool, cx: &mut Context<Self>) -> Div {
        let work = column()
            .child(self.status(cx))
            // Settings open right under the status, where they can be seen.
            .when(self.settings_open, |d| d.child(self.settings(cx)))
            .child(self.gaming(cx));
        if wide {
            // The cards reach the edges and the bottom of a big window.
            div()
                .flex()
                .flex_1()
                .gap(px(16.))
                .child(
                    work.child(self.activity(true, cx).flex_1())
                        .flex_1()
                        .min_w_0(),
                )
                .child(
                    column()
                        .child(self.earnings(cx).flex_1())
                        .flex_1()
                        .min_w_0(),
                )
        } else {
            column()
                .child(work)
                .child(self.earnings(cx))
                .child(self.activity(false, cx))
        }
    }
}

const THUMB_MIN: f32 = 48.;

impl Ekido {
    /// The thumb's height and how far it can travel, when there is something to scroll to.
    fn thumb(&self) -> Option<(f32, f32)> {
        let view = f32::from(self.scroll.bounds().size.height);
        let max = f32::from(self.scroll.max_offset().y);
        if max < 1. || view <= THUMB_MIN {
            return None;
        }
        let height = (view * view / (view + max)).max(THUMB_MIN);
        Some((height, view - height))
    }

    /// Moves the page so the thumb's middle is at this height in the window.
    fn scroll_to(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some((height, travel)) = self.thumb() else {
            return;
        };
        let top = f32::from(self.scroll.bounds().top());
        let part = ((f32::from(y) - top - height / 2.) / travel).clamp(0., 1.);
        let mut offset = self.scroll.offset();
        offset.y = px(-part * f32::from(self.scroll.max_offset().y));
        self.scroll.set_offset(offset);
        cx.notify();
    }

    /// A bar that shows there is more below, and can be clicked or pulled with the mouse.
    fn scrollbar(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (height, travel) = self.thumb()?;
        let max = f32::from(self.scroll.max_offset().y);
        let part = (-f32::from(self.scroll.offset().y) / max).clamp(0., 1.);
        Some(
            div()
                .id("scrollbar")
                .absolute()
                .top_0()
                .right_0()
                .h_full()
                .w(px(16.))
                .bg(rgb(SURFACE_2))
                .cursor_pointer()
                .child(
                    div()
                        .absolute()
                        .top(px(part * travel))
                        .right(px(3.))
                        .w(px(10.))
                        .h(px(height))
                        .rounded_full()
                        .bg(rgb(if self.dragging { ACCENT } else { MUTED })),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.dragging = true;
                        this.scroll_to(event.position.y, cx);
                    }),
                ),
        )
    }
}

impl Render for Ekido {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A wide or maximised window gets two columns on the earning screen.
        let wide = window.viewport_size().width >= px(860.) && self.page.is_none();
        let body = match self.page {
            None => self.earn(wide, cx),
            Some(_) => column().flex_1().child(self.hub.clone()),
        };

        self.drawn_max = f32::from(self.scroll.max_offset().y);
        let bar = self.scrollbar(cx);
        let page = div()
            .id("shell")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(rgb(PAPER))
            .text_color(rgb(INK))
            .font_family("Segoe UI")
            .text_size(px(14.))
            .child(
                column()
                    .w_full()
                    .min_h_full()
                    .px(px(20.))
                    .py(px(16.))
                    .child(self.header(cx))
                    .child(self.tabs(cx))
                    .child(body)
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .text_center()
                            .child(SharedString::from(tr(
                                "Closing hides Ekido beside the clock. Quit from the tray to stop.",
                            ))),
                    ),
            );

        // Pulling keeps going wherever the pointer wanders, until the button is let go.
        div()
            .relative()
            .size_full()
            .child(page)
            .children(bar)
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.dragging && event.dragging() {
                    this.scroll_to(event.position.y, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.dragging = false;
                    cx.notify();
                }),
            )
    }
}

pub fn column() -> Div {
    div().flex().flex_col().gap(px(12.))
}

pub fn small(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(INK_2))
        .child(SharedString::from(tr(&text.into())))
}

pub fn alert(text: impl Into<SharedString>) -> Div {
    div()
        .p(px(10.))
        .rounded(px(10.))
        .bg(rgb(DANGER_SOFT))
        .text_color(rgb(DANGER))
        .text_size(px(12.5))
        .child(SharedString::from(tr(&text.into())))
}

pub fn progress(part: f32) -> Div {
    div()
        .h(px(8.))
        .w_full()
        .rounded_full()
        .bg(rgb(SURFACE_3))
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(rgb(ACCENT))
                .w(gpui::relative(part)),
        )
}

/// The one main action of a card.
pub fn primary(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    button(id, label)
        .py(px(9.))
        .bg(rgb(ACCENT))
        .border_color(rgb(ACCENT))
        .text_color(rgb(PAPER))
}

pub fn quiet(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    button(id, label)
        .py(px(9.))
        .bg(rgb(SURFACE_2))
        .border_color(rgb(LINE_STRONG))
}

pub fn card() -> Div {
    div()
        .px(px(18.))
        .py(px(14.))
        .rounded(px(16.))
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(PAPER))
        .shadow_sm()
}

pub fn title(text: impl Into<SharedString>) -> Div {
    let text = tr(&text.into());
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::BOLD)
        .child(SharedString::from(text))
}

fn button(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(12.))
        .border_1()
        .cursor_pointer()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(13.))
        .active(|s| s.opacity(0.8))
        .child(SharedString::from(tr(label)))
}

pub fn link(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.))
        .py(px(5.))
        .rounded(px(10.))
        .cursor_pointer()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(13.))
        .text_color(rgb(INK_2))
        .hover(|s| s.bg(rgb(SURFACE_2)))
        .child(SharedString::from(tr(label)))
}
