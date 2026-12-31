//! The window, drawn by GPUI in Ekido's Kesari Ink instrument look (`android/DESIGN.md`, "the sash").
//! At rest: ink & paper (light or dark). While working: the entire app turns saffron (#FE5000).

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Div, ElementId, Entity, FontWeight, Image, ImageFormat, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, ScrollHandle, SharedString, Stateful, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, img, prelude::*, px, rgb, size,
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
use crate::theme::{self, Palette};

// Exported constants still referenced by customer subpages (`pages.rs` & `account.rs`).
pub const PAPER: u32 = 0xffffff;
pub const ACCENT: u32 = 0xfe5000;
pub const DANGER: u32 = 0xb91c1c;

pub fn surface_color() -> u32 {
    crate::theme::palette(false, crate::theme::dark()).surface
}

pub fn accent_soft_color() -> u32 {
    crate::theme::palette(false, crate::theme::dark()).accent_soft
}

pub fn border_color() -> u32 {
    crate::theme::palette(false, crate::theme::dark()).border
}

const LOGO: &[u8] = include_bytes!("../assets/logo.svg");

/// The settings form's boxes. Advanced fields live under a toggle so defaults stay quiet.
struct Form {
    name: Entity<TextInput>,
    games: Entity<TextInput>,
    price: Entity<TextInput>,
    delay: Entity<TextInput>,
    coordinator: Entity<TextInput>,
}

struct Ekido {
    ctx: AppContext,
    hub: Entity<Hub>,
    /// `None` is the Earn screen; `Some(page)` shows Train, Models, Assistant or Account.
    page: Option<Page>,
    snap: Snapshot,
    logo: Arc<Image>,
    font: SharedString,
    form: Form,
    settings_open: bool,
    advanced_open: bool,
    log_open: bool,
    bulk_invite: Entity<TextInput>,
    failure: Arc<Mutex<Option<String>>>,
    shown_failure: Option<String>,
    scroll: ScrollHandle,
    dragging: bool,
    drawn_max: f32,
    feedback: Option<&'static str>,
    dark_mode: bool,
    link_dismissed_for: Option<String>,
}

pub fn run(ctx: AppContext) {
    i18n::load(&ctx.paths.data_dir);
    theme::load(&ctx.paths.data_dir);
    application().run(move |cx: &mut App| {
        input::bind_keys(cx);
        let font = theme::load_font(cx, &ctx.paths.data_dir);
        let (mut w, mut h) = (1080.0_f32, 680.0_f32);
        if let Some(display) = cx.primary_display() {
            let db = display.bounds();
            w = w.min((f32::from(db.size.width) - 48.0).max(480.0));
            h = h.min((f32::from(db.size.height) - 88.0).max(520.0));
        }
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Ekido".into()),
                ..Default::default()
            }),
            window_min_size: Some(size(px(436.), px(540.))),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            if let Ok(handle) = HasWindowHandle::window_handle(window)
                && let RawWindowHandle::Win32(win32) = handle.as_raw()
            {
                shell::remember_main_window(win32.hwnd.get());
            }
            window.on_window_should_close(cx, |_, _| {
                shell::hide_main_window();
                false
            });
            cx.new(|cx| Ekido::new(ctx, font, cx))
        });
        opened.detach_and_log_err(cx);
        cx.activate(true);
    });
}

impl Ekido {
    fn new(ctx: AppContext, font: SharedString, cx: &mut Context<Self>) -> Self {
        let mut field = |hint: &'static str| cx.new(|cx| TextInput::new(hint, cx));
        let form = Form {
            name: field("Gaming PC"),
            games: field("mygame.exe, launcher.exe"),
            price: field("0.002"),
            delay: field("15"),
            coordinator: field("wss://…"),
        };
        let bulk_invite = field("Invite code");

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
        cx.observe(&hub, |this, hub, cx| {
            if this.page.is_some() {
                this.page = Some(hub.read(cx).page);
            }
            let uid = hub.read(cx).user_id();
            this.ctx.sync_linked_state(uid.as_deref());
            cx.notify();
        })
        .detach();

        let mut app = Self {
            snap: ctx.snapshot(),
            ctx,
            hub,
            page: None, // Land directly on Earn (the PC's instrument view).
            logo: Arc::new(Image::from_bytes(ImageFormat::Svg, LOGO.to_vec())),
            font,
            form,
            settings_open: false,
            advanced_open: false,
            log_open: false,
            bulk_invite,
            failure: Arc::default(),
            shown_failure: None,
            scroll: ScrollHandle::new(),
            dragging: false,
            drawn_max: 0.,
            feedback: None,
            dark_mode: theme::dark(),
            link_dismissed_for: None,
        };
        app.check_pending_link(cx);
        app
    }

    fn pal(&self) -> Palette {
        theme::palette(self.snap.state == State::Working, self.dark_mode)
    }

    fn check_pending_link(&mut self, cx: &mut Context<Self>) {
        if let Some(raw) = shell::take_pending_link(&self.ctx.paths.data_dir) {
            self.page = Some(Page::Models);
            self.scroll.set_offset(gpui::Point::default());
            self.hub
                .update(cx, |hub, cx| hub.sign_in_with_link(raw, cx));
            cx.notify();
        }
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        self.check_pending_link(cx);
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
                (&self.form.games, &games),
                (&self.form.price, &s.price_per_step),
                (&self.form.delay, &delay),
                (&self.form.coordinator, &s.coordinator_url),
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

    fn header(&self, p: Palette, wide: bool, cx: &mut Context<Self>) -> Div {
        let nav_item = |label: &'static str, page: Option<Page>| {
            let active = self.page == page
                || (page == Some(Page::Train) && self.page == Some(Page::Assistant));
            div()
                .id(label)
                .flex_1()
                .px(px(12.))
                .py(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .map(|d| {
                    if active {
                        d.bg(rgb(p.accent_soft)).text_color(rgb(p.accent_text))
                    } else {
                        d.text_color(rgb(p.muted))
                            .hover(|s| s.text_color(rgb(p.text)).bg(rgb(p.surface)))
                    }
                })
                .child(SharedString::from(tr(label)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.page = page;
                    this.scroll.set_offset(gpui::Point::default());
                    if let Some(target) = page {
                        this.hub.update(cx, |hub, cx| hub.show(target, cx));
                    }
                    cx.notify();
                }))
        };

        let account_active = self.page == Some(Page::Account);
        let signed_in = self.hub.read(cx).user_id().is_some();

        let brand = div()
            .flex()
            .items_center()
            .gap(px(9.))
            .child(img(self.logo.clone()).size(px(26.)))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.text))
                    .child("Ekido"),
            )
            .child(
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(p.border))
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .child(SharedString::from(tr("TEST NETWORK"))),
            );

        let nav = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .p(px(3.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.card))
            .child(nav_item("Train", Some(Page::Train)))
            .child(nav_item("Models", Some(Page::Models)))
            .child(nav_item("Earn", None));

        let actions = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .child(
                div()
                    .id("theme-toggle")
                    .px(px(9.))
                    .py(px(5.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.card))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .hover(|s| s.text_color(rgb(p.text)).bg(rgb(p.surface)))
                    .child(SharedString::from(tr(if self.dark_mode {
                        "Light"
                    } else {
                        "Dark"
                    })))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dark_mode = theme::toggle(&this.ctx.paths.data_dir);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("lang-toggle")
                    .px(px(9.))
                    .py(px(5.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.card))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .hover(|s| s.text_color(rgb(p.text)).bg(rgb(p.surface)))
                    .child(if i18n::hindi() { "EN" } else { "हि" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        i18n::switch(&this.ctx.paths.data_dir);
                        this.hub.update(cx, |_, cx| cx.notify());
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("account-avatar")
                    .size(px(30.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(if account_active || signed_in {
                        p.accent
                    } else {
                        p.border
                    }))
                    .bg(rgb(if account_active {
                        p.accent_soft
                    } else {
                        p.card
                    }))
                    .text_color(rgb(if account_active {
                        p.accent_text
                    } else {
                        p.text
                    }))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(if signed_in { "●" } else { "A" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.page = Some(Page::Account);
                        this.scroll.set_offset(gpui::Point::default());
                        this.hub.update(cx, |hub, cx| hub.show(Page::Account, cx));
                        cx.notify();
                    })),
            );

        if wide {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(14.))
                .child(brand)
                .child(nav.w(px(320.)))
                .child(actions)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(brand)
                        .child(actions),
                )
                .child(nav.w_full())
        }
    }

    /// The signature two-band Ekido sash strip (satin-flat, geometric, no gloss or neon).
    fn sash_bar(&self, p: Palette) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .w_full()
            .child(
                div()
                    .h(px(6.))
                    .w_full()
                    .rounded(px(3.))
                    .bg(rgb(p.sash_main)),
            )
            .child(
                div()
                    .h(px(2.))
                    .w(gpui::relative(0.62))
                    .rounded(px(1.))
                    .bg(rgb(p.sash_thin)),
            )
    }

    fn hero_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let snap = &self.snap;
        let earn = &snap.earnings;
        let (word, dot_color) = match snap.state {
            State::NotInstalled => ("Not set up yet", p.muted),
            State::Installing => ("Setting up", p.accent),
            State::Ready if snap.detail.starts_with("Connecting") => ("Connecting…", p.warn),
            State::Ready => ("Ready", p.good),
            State::Working => ("Working", p.text),
            State::Paused => ("Paused", p.warn),
            State::Error => ("Needs attention", p.danger),
        };
        let gaming = snap.state == State::Paused && snap.pause_reason == Some(PauseReason::Gaming);
        let (btn_label, quiet_btn) = match snap.state {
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

        // Hero card shows training earnings ONLY (never summed with bulk).
        let hero_figure = if earn.last_checked.is_some() {
            earn.today_label()
        } else {
            "₹—".to_string()
        };
        let hero_caption = if earn.last_checked.is_some() {
            if earn.today_paise.is_some() {
                format!("{} {}", tr("Today"), tr("· Test money"))
            } else {
                tr("Couldn't check earnings")
            }
        } else if earn.kit_update_needed {
            tr("Update kit for ₹ earnings")
        } else if earn.error.is_some() {
            tr("Couldn't check earnings")
        } else if snap.kit_installed {
            tr("Checking earnings…")
        } else {
            tr("Not set up yet")
        };

        themed_card(p)
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(self.sash_bar(p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().size(px(8.)).rounded_full().bg(rgb(dot_color)))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(p.text))
                                    .child(SharedString::from(tr(word))),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.muted))
                            .child(SharedString::from(snap.settings.provider_name.clone())),
                    ),
            )
            // Single oversized focal figure.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(38.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(p.text))
                            .child(SharedString::from(hero_figure)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.muted))
                            .child(SharedString::from(hero_caption)),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(if p.working { p.text } else { p.muted }))
                    .child(SharedString::from(tr(&snap.detail))),
            )
            .when(installing, |card| {
                let pct = snap.install_progress.unwrap_or(0).min(100);
                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .h(px(6.))
                                .w_full()
                                .rounded(px(3.))
                                .bg(rgb(p.surface))
                                .child(
                                    div()
                                        .h_full()
                                        .rounded(px(3.))
                                        .bg(rgb(p.accent))
                                        .w(gpui::relative(f32::from(pct) / 100.)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(p.muted))
                                .child(format!("{pct}%")),
                        ),
                )
            })
            .when_some(error, |card, error| {
                card.child(
                    div()
                        .p(px(10.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(p.danger))
                        .bg(rgb(p.danger_bg))
                        .text_color(rgb(p.danger))
                        .text_size(px(12.5))
                        .child(error),
                )
            })
            .child(
                div()
                    .id("primary-action")
                    .w_full()
                    .py(px(11.))
                    .rounded(px(10.))
                    .border_1()
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .map(|b| {
                        if quiet_btn && !p.working {
                            b.bg(rgb(p.surface))
                                .border_color(rgb(p.border))
                                .text_color(rgb(p.text))
                                .hover(|s| s.opacity(0.9))
                        } else {
                            b.bg(rgb(p.btn_primary_bg))
                                .border_color(rgb(p.btn_primary_bg))
                                .text_color(rgb(p.btn_primary_fg))
                                .hover(|s| s.opacity(0.9))
                        }
                    })
                    .when(installing, |b| b.opacity(0.55))
                    .child(SharedString::from(tr(btn_label)))
                    .on_click(cx.listener(|this, _, _, _| this.background(|ctx| ctx.toggle()))),
            )
    }

    fn gpu_card(&self, p: Palette) -> Div {
        let detected = match &self.snap.gpu {
            crate::gpu::GpuStatus::Detected(g) => Some(g),
            _ => None,
        };
        let mut card = themed_card(p).flex().flex_col().gap(px(10.)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_label(p, "GPU"))
                .children(detected.map(|g| {
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(p.muted))
                        .child(g.name.clone())
                })),
        );

        match &self.snap.gpu {
            crate::gpu::GpuStatus::Detected(g) => {
                let stat = |label: &'static str, value: String| {
                    div()
                        .flex_1()
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(rgb(p.surface))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(p.muted))
                                .child(SharedString::from(tr(label))),
                        )
                        .child(
                            div()
                                .text_size(px(17.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(p.text))
                                .child(value),
                        )
                };
                card = card
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(stat("Temperature", format!("{} °C", g.temp_c)))
                            .child(stat("Load", format!("{}%", g.util_pct)))
                            .child(stat("Memory", g.mem_label())),
                    )
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded(px(2.))
                            .bg(rgb(p.surface))
                            .child(
                                div()
                                    .h_full()
                                    .rounded(px(2.))
                                    .bg(rgb(p.accent))
                                    .w(gpui::relative(g.mem_ratio())),
                            ),
                    );
            }
            crate::gpu::GpuStatus::NoNvidia => {
                card = card.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(p.muted))
                        .child(SharedString::from(tr("CPU mode · No NVIDIA GPU detected"))),
                );
            }
            crate::gpu::GpuStatus::Unavailable => {
                card = card.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(p.muted))
                        .child(SharedString::from(tr("GPU information unavailable"))),
                );
            }
        }
        card
    }

    fn earnings_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let earn = &self.snap.earnings;
        let proof_url = earn.latest_proof_url.clone();

        themed_card(p)
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_label(p, "Earnings"))
                    .child(quiet_link(p, "refresh", "Refresh").on_click(cx.listener(
                        |this, _, _, _| {
                            this.background(|ctx| {
                                ctx.refresh_earnings();
                                Ok(())
                            })
                        },
                    ))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .p(px(10.))
                            .rounded(px(10.))
                            .bg(rgb(p.surface))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(p.muted))
                                    .child(SharedString::from(tr("Today"))),
                            )
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(p.text))
                                    .child(if earn.last_checked.is_some() {
                                        earn.today_label()
                                    } else {
                                        "₹—".to_string()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .p(px(10.))
                            .rounded(px(10.))
                            .bg(rgb(p.surface))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(p.muted))
                                    .child(SharedString::from(tr("All time"))),
                            )
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(p.text))
                                    .child(if earn.last_checked.is_some() {
                                        earn.total_label()
                                    } else {
                                        "₹—".to_string()
                                    }),
                            ),
                    ),
            )
            .when_some(proof_url, |card, url| {
                card.child(
                    quiet_link(p, "view-proof", "View proof on BaseScan")
                        .on_click(cx.listener(move |_, _, _, _| shell::open_https_url(&url))),
                )
            })
            .child(
                div()
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(rgb(p.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.5))
                    .text_color(rgb(p.muted))
                    .child(SharedString::from(tr(if earn.kit_update_needed {
                        "Update kit for ₹ earnings"
                    } else {
                        "Test money on Base Sepolia · no real funds."
                    })))
                    .children(if self.snap.device_linked {
                        Some(SharedString::from(tr("Account linked")))
                    } else {
                        self.snap.wallet_short.clone().map(SharedString::from)
                    }),
            )
            .when_some(earn.error.clone(), |card, error| {
                card.child(
                    div()
                        .p(px(8.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.surface))
                        .text_color(rgb(p.text))
                        .text_size(px(12.))
                        .child(error),
                )
            })
    }

    fn bulk_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let bulk = &self.snap.bulk;
        let mut card = themed_card(p).flex().flex_col().gap(px(10.)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_label(p, "Bulk runs"))
                .children(bulk.joined.then(|| {
                    let paused = bulk.paused;
                    quiet_link(p, "bulk-toggle", if paused { "Resume" } else { "Pause" }).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.background(move |ctx| {
                                ctx.set_bulk_paused(!paused);
                                Ok(())
                            });
                            cx.notify();
                        }),
                    )
                })),
        );

        if !bulk.joined || bulk.needs_reregister {
            let can_join = !bulk.joined && !bulk.needs_reregister && !bulk.joining;
            card = card
                .child(div().text_size(px(12.5)).text_color(rgb(p.muted)).child(
                    SharedString::from(tr(if bulk.needs_reregister {
                        "Saved bulk key could not be unlocked. Register again to get a new device ID."
                    } else {
                        "Join with an invite code to answer bulk rows when this PC isn't training."
                    })),
                ))
                .when(bulk.needs_reregister, |c| {
                    c.child(quiet_link(p, "bulk-reset", "Register again").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.background(|ctx| {
                                ctx.reset_bulk_registration();
                                Ok(())
                            });
                            cx.notify();
                        }),
                    ))
                })
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(self.bulk_invite.clone()))
                        .child(
                            div()
                                .id("bulk-join")
                                .px(px(14.))
                                .py(px(8.))
                                .rounded(px(10.))
                                .bg(rgb(p.btn_primary_bg))
                                .text_color(rgb(p.btn_primary_fg))
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .flex()
                                .items_center()
                                .when(can_join, |b| {
                                    b.cursor_pointer()
                                        .hover(|s| s.opacity(0.9))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let code = this.bulk_invite.read(cx).text();
                                            this.background(move |ctx| ctx.join_bulk(&code));
                                            cx.notify();
                                        }))
                                })
                                .when(!can_join, |b| b.opacity(0.45))
                                .child(SharedString::from(tr(if bulk.joining {
                                    "Joining…"
                                } else {
                                    "Join"
                                }))),
                        ),
                );
        } else {
            let today_label = bulk.today_label();
            let week_label = bulk.week_label();
            let total_label = bulk.total_label();
            let pieces_text = bulk
                .total_pieces
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".to_string());
            let rows_text = bulk
                .total_rows
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".to_string());
            let stat_tile = |label: &'static str, value: String| {
                div()
                    .flex_1()
                    .p(px(10.))
                    .rounded(px(10.))
                    .bg(rgb(p.surface))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(p.muted))
                            .child(SharedString::from(tr(label))),
                    )
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(p.text))
                            .child(value),
                    )
            };
            card = card
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(if bulk.active_label.is_some() {
                            p.text
                        } else {
                            p.muted
                        }))
                        .child(SharedString::from(tr(&bulk.status))),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(stat_tile("Today", today_label))
                        .child(stat_tile("This week", week_label))
                        .child(stat_tile("All time", total_label)),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(p.muted))
                        .child(format!(
                            "{pieces_text} pieces · {rows_text} rows · {}",
                            tr("Test money · Training comes first")
                        )),
                );

            if !bulk.rounds.is_empty() {
                let best = bulk.best_tokens_per_sec().max(1);
                let count = bulk.rounds.len();
                let mut bars = div().flex().items_end().gap(px(4.)).h(px(64.)).w_full();
                for (idx, r) in bulk.rounds.iter().enumerate() {
                    let ratio = (r.tokens_per_sec() as f32 / best as f32).clamp(0.12, 1.0);
                    let is_latest = idx + 1 == count;
                    bars = bars.child(
                        div()
                            .flex_1()
                            .h(px(64. * ratio))
                            .rounded(px(3.))
                            .bg(rgb(if is_latest { p.accent } else { p.border })),
                    );
                }
                let mut recent = div().flex().flex_col().gap(px(4.));
                for r in bulk.rounds.iter().rev().take(5) {
                    let tps = r.tokens_per_sec();
                    let time_str = r.formatted_time();
                    let left = if time_str.is_empty() {
                        format!("{} rows done", r.rows)
                    } else {
                        format!("{} rows done · {time_str}", r.rows)
                    };
                    recent = recent.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.5))
                            .child(div().text_color(rgb(p.text)).child(left))
                            .child(
                                div()
                                    .text_color(rgb(p.muted))
                                    .child(format!("{tps} tokens/s")),
                            ),
                    );
                }
                card = card.child(
                    div()
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(rgb(p.surface))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(p.muted))
                                        .child(SharedString::from(tr("Speed of the last rounds"))),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(p.text))
                                        .child(format!(
                                            "Best: {} tokens/s",
                                            bulk.best_tokens_per_sec()
                                        )),
                                ),
                        )
                        .child(bars)
                        .child(recent),
                );
            } else {
                card = card.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(p.muted))
                        .child(SharedString::from(tr("No completed bulk rounds yet."))),
                );
            }
        }

        if let Some(err) = bulk.error.clone() {
            card = card.child(
                div()
                    .p(px(8.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(p.danger))
                    .bg(rgb(p.danger_bg))
                    .text_color(rgb(p.danger))
                    .text_size(px(12.))
                    .child(err),
            );
        }
        card
    }

    fn controls_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let game_on = self.snap.settings.pause_for_games;
        let startup_on = self.snap.start_with_windows;
        let switch = |id: &'static str, on: bool| {
            div()
                .id(id)
                .flex_none()
                .w(px(38.))
                .h(px(22.))
                .p(px(3.))
                .rounded_full()
                .cursor_pointer()
                .flex()
                .bg(rgb(if on { p.accent } else { p.border }))
                .map(|d| {
                    if on {
                        d.justify_end()
                    } else {
                        d.justify_start()
                    }
                })
                .child(div().size(px(16.)).rounded_full().bg(rgb(PAPER)))
        };

        themed_card(p)
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(p.text))
                                    .child(SharedString::from(tr("Pause while gaming"))),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(p.muted))
                                    .child(SharedString::from(tr("Pauses for recognised games"))),
                            ),
                    )
                    .child(switch("game-toggle", game_on).on_click(cx.listener(
                        move |this, _, _, _| {
                            this.background(move |ctx| ctx.set_pause_for_games(!game_on))
                        },
                    ))),
            )
            .child(div().h(px(1.)).bg(rgb(p.border)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(p.text))
                                    .child(SharedString::from(tr("Start with Windows"))),
                            )
                            .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(
                                SharedString::from(tr(
                                    "Opens Ekido beside the clock when you sign in",
                                )),
                            )),
                    )
                    .child(switch("startup-toggle", startup_on).on_click(cx.listener(
                        move |this, _, _, _| {
                            this.background(move |ctx| ctx.set_start_with_windows(!startup_on))
                        },
                    ))),
            )
            .child(div().h(px(1.)).bg(rgb(p.border)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_label(p, "Settings"))
                    .child(
                        quiet_link(
                            p,
                            "settings-toggle",
                            if self.settings_open { "Close" } else { "Edit" },
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
                    ),
            )
    }

    fn settings_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let field = |label: &'static str, input: &Entity<TextInput>| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(SharedString::from(tr(label))),
                )
                .child(input.clone())
        };
        themed_card(p)
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(section_label(p, "Settings"))
            .child(field("Display name", &self.form.name))
            .child(field(
                "Extra games to pause for (comma-separated .exe)",
                &self.form.games,
            ))
            .child(
                quiet_link(
                    p,
                    "advanced-toggle",
                    if self.advanced_open {
                        "▼ Advanced"
                    } else {
                        "▶ Advanced"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.advanced_open = !this.advanced_open;
                    cx.notify();
                })),
            )
            .when(self.advanced_open, |card| {
                card.child(
                    div()
                        .p(px(10.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.surface))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(field("Coordinator address", &self.form.coordinator))
                        .child(field("Price per step (test USDC)", &self.form.price))
                        .child(field("Resume delay (seconds)", &self.form.delay)),
                )
            })
            .children(self.feedback.map(|text| {
                div()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(text)
            }))
            .child(
                div()
                    .id("save-settings")
                    .w_full()
                    .py(px(9.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(p.border))
                    .bg(rgb(p.surface))
                    .text_color(rgb(p.text))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .child(SharedString::from(tr("Save settings")))
                    .on_click(cx.listener(|this, _, _, cx| this.save_settings(cx))),
            )
    }

    fn activity_card(&self, p: Palette, always_open: bool, cx: &mut Context<Self>) -> Div {
        let open = always_open || self.log_open;
        let label = if open {
            "▼ Activity log"
        } else {
            "▶ Activity log"
        };
        let from = self.snap.logs.len().saturating_sub(12);
        let mut lines = self.snap.logs[from..].to_vec();
        if lines.is_empty() {
            lines.push("Nothing yet. What the app does shows up here.".into());
        }
        themed_card(p)
            .child(
                quiet_link(p, "log", label).on_click(cx.listener(|this, _, _, cx| {
                    this.log_open = !this.log_open;
                    cx.notify();
                })),
            )
            .when(open, |card| {
                card.child(
                    div()
                        .mt(px(8.))
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(rgb(p.surface))
                        .text_color(rgb(p.text))
                        .font_family("Consolas")
                        .text_size(px(11.))
                        .children(lines.into_iter().map(|line| div().child(line))),
                )
            })
    }

    fn link_prompt_card(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let uid = self.hub.read(cx).user_id()?;
        let need_kit_link = self.snap.kit_installed && !self.snap.device_linked;
        let need_bulk_link = self.snap.bulk.joined && !self.snap.bulk_linked;
        if (!need_kit_link && !need_bulk_link)
            || self.link_dismissed_for.as_deref() == Some(uid.as_str())
        {
            return None;
        }
        let email = self
            .hub
            .read(cx)
            .user_email()
            .unwrap_or_else(|| "your account".into());
        let uid_for_link = uid.clone();
        let uid_for_skip = uid;
        let client = self.hub.read(cx).client();
        Some(
            themed_card(p)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(p.text))
                        .child(format!("Link this PC to {email}?")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(quiet_link(p, "link-skip", "Not now").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.link_dismissed_for = Some(uid_for_skip.clone());
                                cx.notify();
                            },
                        )))
                        .child(
                            div()
                                .id("link-confirm")
                                .px(px(10.))
                                .py(px(5.))
                                .rounded(px(8.))
                                .bg(rgb(p.btn_primary_bg))
                                .text_color(rgb(p.btn_primary_fg))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .child(SharedString::from(tr("Link PC")))
                                .on_click(cx.listener(move |this, _, _, _| {
                                    let uid = uid_for_link.clone();
                                    let client = client.clone();
                                    this.background(move |ctx| {
                                        ctx.link_device_once(&uid, &client);
                                        Ok(())
                                    });
                                })),
                        ),
                ),
        )
    }

    fn earn(&mut self, p: Palette, wide: bool, cx: &mut Context<Self>) -> Div {
        let link_prompt = self.link_prompt_card(p, cx);
        let left = column()
            .children(link_prompt)
            .child(self.hero_card(p, cx))
            .when(self.settings_open, |d| d.child(self.settings_card(p, cx)))
            .child(self.controls_card(p, cx));
        if wide {
            div()
                .flex()
                .flex_1()
                .gap(px(14.))
                .child(left.flex_1().min_w_0())
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .child(self.gpu_card(p))
                        .child(self.earnings_card(p, cx))
                        .child(self.bulk_card(p, cx))
                        .child(self.activity_card(p, true, cx).flex_1()),
                )
        } else {
            column()
                .child(left)
                .child(self.gpu_card(p))
                .child(self.earnings_card(p, cx))
                .child(self.bulk_card(p, cx))
                .child(self.activity_card(p, false, cx))
        }
    }
}

const THUMB_MIN: f32 = 48.;

impl Ekido {
    fn thumb(&self) -> Option<(f32, f32)> {
        let view = f32::from(self.scroll.bounds().size.height);
        let max = f32::from(self.scroll.max_offset().y);
        if max < 1. || view <= THUMB_MIN {
            return None;
        }
        let height = (view * view / (view + max)).max(THUMB_MIN);
        Some((height, view - height))
    }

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

    fn scrollbar(&self, p: Palette, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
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
                .w(px(12.))
                .bg(rgb(p.bg))
                .cursor_pointer()
                .child(
                    div()
                        .absolute()
                        .top(px(part * travel))
                        .right(px(2.))
                        .w(px(8.))
                        .h(px(height))
                        .rounded_full()
                        .bg(rgb(if self.dragging { p.accent } else { p.border })),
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
        let p = self.pal();
        let wide = window.viewport_size().width >= px(820.) && self.page.is_none();
        let body = match self.page {
            None => self.earn(p, wide, cx),
            Some(_) => column().flex_1().child(self.hub.clone()),
        };

        self.drawn_max = f32::from(self.scroll.max_offset().y);
        let bar = self.scrollbar(p, cx);
        let page = div()
            .id("shell")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(rgb(p.bg))
            .text_color(rgb(p.text))
            .font_family(self.font.clone())
            .text_size(px(14.))
            .child(
                column()
                    .w_full()
                    .min_h_full()
                    .px(px(20.))
                    .py(px(16.))
                    .child(self.header(p, wide, cx))
                    .child(body)
                    .child(
                        div()
                            .mt(px(4.))
                            .text_size(px(11.5))
                            .text_color(rgb(p.muted))
                            .text_center()
                            .child(SharedString::from(tr(
                                "Closing hides Ekido beside the clock. Quit from the tray to stop.",
                            ))),
                    ),
            );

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

fn themed_card(p: Palette) -> Div {
    div()
        .px(px(16.))
        .py(px(14.))
        .rounded(px(14.))
        .border_1()
        .border_color(rgb(p.border))
        .bg(rgb(p.card))
}

fn section_label(p: Palette, text: &'static str) -> Div {
    div()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(p.text))
        .child(SharedString::from(tr(text)))
}

fn quiet_link(p: Palette, id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(8.))
        .py(px(4.))
        .rounded(px(8.))
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(12.))
        .text_color(rgb(p.muted))
        .hover(|s| s.text_color(rgb(p.text)).bg(rgb(p.surface)))
        .child(SharedString::from(tr(label)))
}

// Helpers used by customer subpages (`pages.rs`, `account.rs`).
pub fn column() -> Div {
    div().flex().flex_col().gap(px(12.))
}

pub fn small(text: impl Into<SharedString>) -> Div {
    let p = theme::palette(false, theme::dark());
    div()
        .text_size(px(12.))
        .text_color(rgb(p.muted))
        .child(SharedString::from(tr(&text.into())))
}

pub fn alert(text: impl Into<SharedString>) -> Div {
    let p = theme::palette(false, theme::dark());
    div()
        .p(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(p.danger))
        .bg(rgb(p.danger_bg))
        .text_color(rgb(p.danger))
        .text_size(px(12.5))
        .child(SharedString::from(tr(&text.into())))
}

pub fn progress(part: f32) -> Div {
    let p = theme::palette(false, theme::dark());
    div()
        .h(px(6.))
        .w_full()
        .rounded(px(3.))
        .bg(rgb(p.surface))
        .child(
            div()
                .h_full()
                .rounded(px(3.))
                .bg(rgb(p.accent))
                .w(gpui::relative(part)),
        )
}

pub fn primary(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    button(id, label)
        .py(px(9.))
        .bg(rgb(ACCENT))
        .border_color(rgb(ACCENT))
        .text_color(rgb(PAPER))
}

pub fn quiet(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    let p = theme::palette(false, theme::dark());
    button(id, label)
        .py(px(9.))
        .bg(rgb(p.surface))
        .border_color(rgb(p.border))
        .text_color(rgb(p.text))
}

pub fn card() -> Div {
    let p = theme::palette(false, theme::dark());
    div()
        .px(px(16.))
        .py(px(14.))
        .rounded(px(14.))
        .border_1()
        .border_color(rgb(p.border))
        .bg(rgb(p.card))
        .text_color(rgb(p.text))
}

pub fn title(text: impl Into<SharedString>) -> Div {
    let p = theme::palette(false, theme::dark());
    let text = tr(&text.into());
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(p.text))
        .child(SharedString::from(text))
}

fn button(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .border_1()
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(13.))
        .active(|s| s.opacity(0.82))
        .child(SharedString::from(tr(label)))
}

pub fn link(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    let p = theme::palette(false, theme::dark());
    div()
        .id(id)
        .px(px(10.))
        .py(px(5.))
        .rounded(px(10.))
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(13.))
        .text_color(rgb(p.muted))
        .hover(|s| s.bg(rgb(p.surface)).text_color(rgb(p.text)))
        .child(SharedString::from(tr(label)))
}
