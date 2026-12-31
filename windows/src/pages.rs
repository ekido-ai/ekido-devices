//! The customer screens: Assistant, Train, Models and Account. All of them work inside the app.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    Context, Div, Entity, FontWeight, PathPromptOptions, SharedString, Window, div, prelude::*, px,
    rgb,
};

use crate::account::Details;
use crate::i18n::say;
use crate::input::TextInput;
use crate::pay;
use crate::platform::{self, ApiError, Client, Job, Me, Order, Prepared, Quote, Recipe};
use crate::ui::*;

/// The website's demo file for the ticket sorter: 20 rows to train on and 20 to test with.
const SAMPLE: &str = include_str!("../assets/sample-tickets.csv");

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Assistant,
    Train,
    Models,
    Account,
}

struct Turn {
    mine: bool,
    text: String,
    recipe: Option<String>,
}

/// Tracks the current account generation and temporary prediction keys created for it.
/// Sharing this with background requests lets us register a key right after creation and revoke
/// it immediately if the account changed while the request was running.
#[derive(Default)]
struct SessionKeys {
    epoch: u64,
    keys: Vec<(String, String)>,
}

impl SessionKeys {
    fn reset(&mut self) -> Vec<(String, String)> {
        self.epoch = self.epoch.wrapping_add(1);
        std::mem::take(&mut self.keys)
    }

    fn register(&mut self, started_epoch: u64, org: String, id: String) -> bool {
        if self.epoch != started_epoch {
            return false;
        }
        let pair = (org, id);
        if !self.keys.contains(&pair) {
            self.keys.push(pair);
        }
        true
    }
}

fn should_apply_reply(current_epoch: u64, started_epoch: u64) -> bool {
    current_epoch == started_epoch
}

fn should_apply_payment_reply(
    current_epoch: u64,
    started_epoch: u64,
    waiting_order: Option<&str>,
    expected_order: &str,
) -> bool {
    should_apply_reply(current_epoch, started_epoch) && waiting_order == Some(expected_order)
}

pub struct Hub {
    client: Client,
    pub details: Details,
    pub invite_box: Entity<TextInput>,
    pub delete_box: Entity<TextInput>,
    pub new_key: Option<String>,
    /// The member or key waiting for a second press.
    pub confirm: Option<String>,
    typing: bool,
    typed: Vec<(String, String)>,
    example: Entity<TextInput>,
    example_answer: Entity<TextInput>,
    pub page: Page,
    me: Option<Me>,
    busy: Option<&'static str>,
    pub error: Option<String>,
    note: Option<String>,

    email: Entity<TextInput>,
    link_box: Entity<TextInput>,
    team: Entity<TextInput>,
    link_sent: bool,
    /// Email address that requested the most recent sign-in link (checked on callback like Android).
    asked_email: Option<String>,

    message: Entity<TextInput>,
    turns: Vec<Turn>,
    conversation: Option<String>,

    recipes: Vec<Recipe>,
    recipe: Option<Recipe>,
    file: Option<Prepared>,
    keep_original: bool,
    quote: Option<Quote>,
    dataset: Option<String>,
    /// Set while a payment is awaited; a new value or `None` ends the older wait.
    waiting: Option<Order>,

    jobs: Vec<Job>,
    job: Option<Job>,
    question: Entity<TextInput>,
    answer: Option<String>,
    /// Model key made by this run of the app: (org, key id, secret, mode).
    key: Option<(String, String, String, String)>,
    /// Shared account generation and all temporary prediction keys created for it.
    session_keys: Arc<Mutex<SessionKeys>>,
    watching: u64,
}

impl Hub {
    pub fn new(client: Client, cx: &mut Context<Self>) -> Self {
        let mut field = |hint: &'static str| cx.new(|cx| TextInput::new(hint, cx));
        let email = field("you@example.com");
        let link_box = field("Paste the sign-in link here");
        let team = field("Team name");
        let message = field("Describe the job, for example: sort my support messages");
        let question = field("Type something for your model");
        let invite_box = field("Email to invite");
        let delete_box = field("DELETE");
        let example = field("An example");
        let example_answer = field("Its right answer");
        Self {
            client,
            details: Details::default(),
            invite_box,
            delete_box,
            new_key: None,
            confirm: None,
            typing: false,
            typed: Vec::new(),
            example,
            example_answer,
            page: Page::Train,
            me: None,
            busy: None,
            error: None,
            note: None,
            email,
            link_box,
            team,
            link_sent: false,
            asked_email: None,
            message,
            turns: Vec::new(),
            conversation: None,
            recipes: Vec::new(),
            recipe: None,
            file: None,
            keep_original: false,
            quote: None,
            dataset: None,
            waiting: None,
            jobs: Vec::new(),
            job: None,
            question,
            answer: None,
            key: None,
            session_keys: Arc::new(Mutex::new(SessionKeys::default())),
            watching: 0,
        }
    }

    fn epoch(&self) -> u64 {
        self.session_keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .epoch
    }

    /// Runs a call off the window's thread and hands the result back to the screen.
    pub fn run<T: Send + 'static>(
        &mut self,
        busy: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(Client) -> platform::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        self.busy = Some(busy);
        self.error = None;
        self.note = None;
        let client = self.client.clone();
        let epoch = self.epoch();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { work(client) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Ignore late replies from a signed-out or previous account.
                if !should_apply_reply(this.epoch(), epoch) {
                    return;
                }
                this.busy = None;
                match result {
                    Ok(value) => done(this, value, cx),
                    Err(err) => this.failed(err, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn failed(&mut self, err: ApiError, cx: &mut Context<Self>) {
        if err.status == 401 {
            self.forget(cx);
            self.error = Some("Please sign in again.".into());
        } else {
            self.error = Some(err.message);
        }
    }

    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.error = None;
        self.note = None;
        self.confirm = None;
        if self.me.is_none() && self.client.has_session() {
            self.run(
                "Signing you in…",
                cx,
                |c| c.me(),
                |this, me, cx| {
                    this.me = Some(me);
                    this.load_page(cx);
                },
            );
        } else {
            self.load_page(cx);
        }
        cx.notify();
    }

    fn load_page(&mut self, cx: &mut Context<Self>) {
        match self.page {
            Page::Train if self.recipes.is_empty() => {
                self.run(
                    "Loading…",
                    cx,
                    |c| c.recipes(),
                    |this, recipes, _| {
                        this.recipes = recipes;
                    },
                );
            }
            Page::Models => self.load_jobs(cx),
            Page::Account => self.load_account(cx),
            _ => {}
        }
    }

    pub fn org(&self) -> Option<String> {
        self.me
            .as_ref()
            .and_then(|m| m.orgs.first())
            .map(|o| o.org_id.clone())
    }

    pub fn text(field: &Entity<TextInput>, cx: &Context<Self>) -> String {
        field.read(cx).text().trim().to_string()
    }

    pub fn clear(field: &Entity<TextInput>, cx: &mut Context<Self>) {
        field.update(cx, |input, cx| input.set("", cx));
    }

    // ---- signing in ----

    fn send_link(&mut self, cx: &mut Context<Self>) {
        let email = Self::text(&self.email, cx);
        if !email.contains('@') {
            self.error = Some("Type your email address first.".into());
            return cx.notify();
        }
        let sent_to = email.clone();
        self.run(
            "Sending…",
            cx,
            move |c| c.start_sign_in(&email),
            move |this, (), _| {
                this.link_sent = true;
                this.asked_email = Some(sent_to);
            },
        );
    }

    pub fn user_id(&self) -> Option<String> {
        self.me.as_ref()?.user_id.clone()
    }

    pub fn user_email(&self) -> Option<String> {
        self.me.as_ref()?.email.clone()
    }

    pub fn client(&self) -> Client {
        self.client.clone()
    }

    pub fn sign_in_with_link(&mut self, raw: String, cx: &mut Context<Self>) {
        if self.me.is_some() {
            self.error =
                Some("Sign out of the current account before opening a sign-in link.".into());
            return cx.notify();
        }
        let Some(token) = platform::token_from(&raw) else {
            self.error = Some("That sign-in link wasn't complete.".into());
            return cx.notify();
        };
        let asked = self.asked_email.clone();
        self.page = Page::Models;
        self.run(
            "Signing in…",
            cx,
            move |c| c.finish_sign_in(&token),
            move |this, me, cx| {
                if let Some(expected) = asked.as_deref()
                    && !me
                        .email
                        .as_deref()
                        .is_some_and(|got| got.eq_ignore_ascii_case(expected))
                {
                    let got = me.email.clone().unwrap_or_else(|| "another account".into());
                    let old_client = this.client.detach_session();
                    std::thread::spawn(move || old_client.sign_out());
                    this.forget(cx);
                    this.error = Some(format!("This link is for {got}, not for {expected}."));
                    return;
                }
                this.forget(cx);
                this.me = Some(me);
                this.load_page(cx);
            },
        );
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(token) = platform::token_from(&Self::text(&self.link_box, cx)) else {
            self.error = Some("Paste the whole link from the email.".into());
            return cx.notify();
        };
        let asked = self.asked_email.clone();
        self.run(
            "Signing in…",
            cx,
            move |c| c.finish_sign_in(&token),
            move |this, me, cx| {
                if let Some(expected) = asked.as_deref()
                    && !me
                        .email
                        .as_deref()
                        .is_some_and(|got| got.eq_ignore_ascii_case(expected))
                {
                    let got = me.email.clone().unwrap_or_else(|| "another account".into());
                    let old_client = this.client.detach_session();
                    std::thread::spawn(move || old_client.sign_out());
                    this.forget(cx);
                    this.error = Some(format!("This link is for {got}, not for {expected}."));
                    return;
                }
                this.forget(cx);
                this.me = Some(me);
                this.load_page(cx);
            },
        );
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        // Detach the live session immediately so opening another page cannot restore it.
        let old_client = self.client.detach_session();
        let to_revoke = self.reset_account(cx);
        self.busy = Some("Signing out…");
        self.error = None;
        self.note = None;
        let epoch = self.epoch();
        cx.spawn(async move |this, cx| {
            let errors = cx
                .background_executor()
                .spawn(async move {
                    let mut errors = Vec::new();
                    for (org, id) in to_revoke {
                        if let Err(err) = old_client.revoke_key(&org, &id) {
                            errors.push(err.message);
                        }
                    }
                    old_client.sign_out();
                    errors
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !should_apply_reply(this.epoch(), epoch) {
                    return;
                }
                this.busy = None;
                if !errors.is_empty() {
                    this.error = Some(format!(
                        "Signed out, but {} temporary key(s) could not be revoked: {}",
                        errors.len(),
                        errors.join("; ")
                    ));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reset_account(&mut self, cx: &mut Context<Self>) -> Vec<(String, String)> {
        let mut to_revoke = self
            .session_keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset();
        if let Some((org, id, ..)) = self.key.take()
            && !to_revoke.contains(&(org.clone(), id.clone()))
        {
            to_revoke.push((org, id));
        }
        self.me = None;
        self.busy = None;
        self.note = None;
        self.confirm = None;
        self.details = Details::default();
        self.new_key = None;
        self.typing = false;
        self.typed.clear();
        self.turns.clear();
        self.conversation = None;
        self.recipes.clear();
        self.recipe = None;
        self.jobs.clear();
        self.job = None;
        self.answer = None;
        self.quote = None;
        self.dataset = None;
        self.waiting = None;
        self.file = None;
        self.keep_original = false;
        self.watching = self.watching.wrapping_add(1);
        self.link_sent = false;
        self.asked_email = None;
        for field in [
            &self.invite_box,
            &self.delete_box,
            &self.example,
            &self.example_answer,
            &self.email,
            &self.link_box,
            &self.team,
            &self.message,
            &self.question,
        ] {
            Self::clear(field, cx);
        }
        to_revoke
    }

    pub fn forget(&mut self, cx: &mut Context<Self>) {
        let _ = self.reset_account(cx);
    }

    fn create_team(&mut self, cx: &mut Context<Self>) {
        let name = Self::text(&self.team, cx);
        if name.is_empty() {
            return;
        }
        self.run(
            "Creating…",
            cx,
            move |c| c.create_org(&name),
            |this, me, cx| {
                this.me = Some(me);
                this.load_page(cx);
            },
        );
    }

    fn sign_in_card(&self, cx: &mut Context<Self>) -> Div {
        card()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(title(match self.page {
                Page::Assistant => "Sign in to use the assistant",
                Page::Train => "Sign in to get a price",
                Page::Models => "Sign in to see your models",
                Page::Account => "Sign in to your account",
            }))
            .child(small(
                "We email you a link. No password, and no website needed.",
            ))
            .child(self.email.clone())
            .child(
                primary("send-link", "Email me a sign-in link")
                    .on_click(cx.listener(|this, _, _, cx| this.send_link(cx))),
            )
            .child(small(if self.link_sent {
                "Sent. In the email, right-click the sign-in button, choose Copy link and paste it below. \
                 Don't open it: the link works only once."
            } else {
                "Already have the email? Paste its link below."
            }))
            .child(self.link_box.clone())
            .child(
                quiet("sign-in", "Sign in").on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
            )
    }

    /// The sign-in or team form, when one is still needed.
    fn gate(&self, cx: &mut Context<Self>) -> Option<Div> {
        match &self.me {
            None => Some(self.sign_in_card(cx)),
            Some(me) if me.orgs.is_empty() => Some(
                card()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(title("Name your team"))
                    .child(small("Your models and jobs belong to a team."))
                    .child(self.team.clone())
                    .child(
                        primary("make-team", "Create team")
                            .on_click(cx.listener(|this, _, _, cx| this.create_team(cx))),
                    ),
            ),
            Some(_) => None,
        }
    }

    // ---- assistant ----

    fn send_message(&mut self, cx: &mut Context<Self>) {
        let message = Self::text(&self.message, cx);
        let Some(org) = self.org() else { return };
        if message.is_empty() || self.busy.is_some() {
            return;
        }
        Self::clear(&self.message, cx);
        self.turns.push(Turn {
            mine: true,
            text: message.clone(),
            recipe: None,
        });
        let conversation = self.conversation.clone();
        self.run(
            "Thinking… this can take a minute.",
            cx,
            move |c| c.assistant(&org, &message, conversation.as_deref()),
            |this, reply, _| {
                this.conversation = reply.conversation_id;
                this.turns.push(Turn {
                    mine: false,
                    text: reply.reply,
                    recipe: reply.proposal.map(|p| p.recipe_id),
                });
            },
        );
    }

    fn start_proposal(&mut self, recipe_id: String, cx: &mut Context<Self>) {
        self.page = Page::Train;
        let choose = move |this: &mut Self| {
            let found = this.recipes.iter().find(|r| r.recipe_id == recipe_id);
            if let Some(recipe) = found.cloned() {
                this.choose(recipe);
            }
        };
        if self.recipes.is_empty() {
            self.run(
                "Loading…",
                cx,
                |c| c.recipes(),
                move |this, recipes, _| {
                    this.recipes = recipes;
                    choose(this);
                },
            );
        } else {
            choose(self);
            cx.notify();
        }
    }

    fn assistant(&self, cx: &mut Context<Self>) -> Div {
        let mut chat = card()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(title("Assistant"));
        if self.turns.is_empty() {
            chat = chat.child(small(
                "Say what you want a model to do, and it suggests which kind to train.",
            ));
        }
        for (i, turn) in self.turns.iter().enumerate() {
            let mut bubble = div()
                .p(px(10.))
                .rounded(px(12.))
                .bg(rgb(if turn.mine {
                    accent_soft_color()
                } else {
                    surface_color()
                }))
                .when(turn.mine, |d| d.ml(px(32.)))
                .when(!turn.mine, |d| d.mr(px(32.)))
                .child(SharedString::from(turn.text.clone()));
            if let Some(recipe) = turn.recipe.clone() {
                bubble = bubble.child(primary(("proposal", i), "Train this").mt(px(8.)).on_click(
                    cx.listener(move |this, _, _, cx| this.start_proposal(recipe.clone(), cx)),
                ));
            }
            chat = chat.child(bubble);
        }
        chat.child(self.message.clone()).child(
            primary("send", "Send").on_click(cx.listener(|this, _, _, cx| this.send_message(cx))),
        )
    }

    // ---- train ----

    fn choose(&mut self, recipe: Recipe) {
        self.recipe = Some(recipe);
        self.file = None;
        self.quote = None;
        self.dataset = None;
        self.waiting = None;
        self.keep_original = false;
        self.typing = false;
        self.typed.clear();
        self.error = None;
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.quote.is_some() {
            self.quote = None;
            self.waiting = None;
        } else {
            self.recipe = None;
            self.file = None;
            self.keep_original = false;
        }
        self.error = None;
        cx.notify();
    }

    fn pick_file(&mut self, cx: &mut Context<Self>) {
        let Some(recipe) = self.recipe.clone() else {
            return;
        };
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a CSV file".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.file = None;
                this.keep_original = false;
                this.run(
                    "Reading the file…",
                    cx,
                    move |_| platform::prepare(&path, &recipe),
                    |this, prepared, _| {
                        this.keep_original = false;
                        this.file = Some(prepared);
                    },
                );
            });
        })
        .detach();
    }

    fn use_sample(&mut self, cx: &mut Context<Self>) {
        let Some(recipe) = self.recipe.clone() else {
            return;
        };
        self.file = None;
        self.keep_original = false;
        self.run(
            "Reading the sample…",
            cx,
            move |_| {
                let path = std::env::temp_dir().join("sample-tickets.csv");
                std::fs::write(&path, SAMPLE)
                    .map_err(|_| ApiError::local("Couldn't write the sample file."))?;
                platform::prepare(&path, &recipe)
            },
            |this, prepared, _| {
                this.keep_original = false;
                this.file = Some(prepared);
            },
        );
    }

    fn add_example(&mut self, cx: &mut Context<Self>) {
        let example = Self::text(&self.example, cx);
        let answer = Self::text(&self.example_answer, cx);
        if example.is_empty() || answer.is_empty() {
            self.error = Some("Type both the example and its right answer.".into());
            return cx.notify();
        }
        self.typed.push((example, answer));
        self.file = None;
        self.keep_original = false;
        self.error = None;
        Self::clear(&self.example, cx);
        Self::clear(&self.example_answer, cx);
        cx.notify();
    }

    fn use_typed(&mut self, cx: &mut Context<Self>) {
        let Some(recipe) = self.recipe.clone() else {
            return;
        };
        let typed = self.typed.clone();
        self.keep_original = false;
        self.run(
            "Checking the examples…",
            cx,
            move |_| platform::prepare_typed(&typed, &recipe),
            |this, prepared, _| {
                this.keep_original = false;
                this.file = Some(prepared);
            },
        );
    }

    fn get_price(&mut self, cx: &mut Context<Self>) {
        let (Some(org), Some(recipe), Some(file)) = (self.org(), &self.recipe, &self.file) else {
            return;
        };
        let recipe = recipe.recipe_id.clone();
        let (rows, removed) = if self.keep_original {
            (file.original.clone(), Default::default())
        } else {
            (file.cleaned.clone(), file.removed.clone())
        };
        self.run(
            "Uploading and pricing…",
            cx,
            move |c| {
                let dataset = c.upload(&org, &recipe, &rows, &removed)?;
                let quote = c.quote(&org, &dataset.dataset_id)?;
                Ok((dataset.dataset_id, quote))
            },
            |this, (dataset, quote), _| {
                this.dataset = Some(dataset);
                this.quote = Some(quote);
            },
        );
    }

    fn new_price(&mut self, cx: &mut Context<Self>) {
        let (Some(org), Some(dataset)) = (self.org(), self.dataset.clone()) else {
            return;
        };
        self.run(
            "Pricing…",
            cx,
            move |c| c.quote(&org, &dataset),
            |this, quote, _| this.quote = Some(quote),
        );
    }

    fn pay(&mut self, cx: &mut Context<Self>) {
        let (Some(quote), Some(recipe)) = (&self.quote, &self.recipe) else {
            return;
        };
        let (quote_id, label) = (quote.quote_id.clone(), recipe.title.clone());
        self.run(
            "Preparing payment…",
            cx,
            move |c| {
                let order = c.order(&quote_id)?;
                let url = pay::serve(&order, &label).map_err(ApiError::local)?;
                Ok((order, url, quote_id))
            },
            |this, (order, url, quote_id), cx| {
                cx.open_url(&url);
                this.waiting = Some(order.clone());
                this.await_payment(order.order_id, quote_id, cx);
            },
        );
    }

    /// Watches the order until the Platform says it is paid, then starts the job once.
    fn await_payment(&mut self, order: String, quote: String, cx: &mut Context<Self>) {
        let Some(org) = self.org() else { return };
        let client = self.client.clone();
        let epoch = self.epoch();
        cx.spawn(async move |this, cx| {
            let mut started = false;
            // Fifteen minutes to pay, then six for the job to appear.
            for tick in 0..630 {
                cx.background_executor()
                    .timer(Duration::from_secs(2))
                    .await;
                let still = this.update(cx, |this, _| {
                    should_apply_payment_reply(
                        this.epoch(),
                        epoch,
                        this.waiting.as_ref().map(|o| o.order_id.as_str()),
                        &order,
                    )
                });
                if !matches!(still, Ok(true)) || (!started && tick >= 450) {
                    break;
                }
                let (c, id) = (client.clone(), order.clone());
                let Ok(status) = cx
                    .background_executor()
                    .spawn(async move { c.order_status(&id) })
                    .await
                else {
                    continue;
                };
                // Re-check account generation and order after the network call returns.
                let still = this.update(cx, |this, _| {
                    should_apply_payment_reply(
                        this.epoch(),
                        epoch,
                        this.waiting.as_ref().map(|o| o.order_id.as_str()),
                        &order,
                    )
                });
                if !matches!(still, Ok(true)) {
                    break;
                }
                if let Some(job) = status.job_id {
                    let _ = this.update(cx, |this, cx| {
                        if should_apply_payment_reply(
                            this.epoch(),
                            epoch,
                            this.waiting.as_ref().map(|o| o.order_id.as_str()),
                            &order,
                        ) {
                            this.job_started(job, cx);
                        }
                    });
                    return;
                }
                if status.error.as_deref() == Some("QUOTE_EXPIRED") {
                    let _ = this.update(cx, |this, cx| {
                        if should_apply_payment_reply(
                            this.epoch(),
                            epoch,
                            this.waiting.as_ref().map(|o| o.order_id.as_str()),
                            &order,
                        ) {
                            this.waiting = None;
                            this.error = Some(
                                "The payment arrived after the price expired. It will be refunded; get a new price."
                                    .into(),
                            );
                            cx.notify();
                        }
                    });
                    return;
                }
                if !started && status.status == "HELD" {
                    started = true;
                    let (c, o, q) = (client.clone(), org.clone(), quote.clone());
                    let result = cx
                        .background_executor()
                        .spawn(async move { c.start_job(&o, &q) })
                        .await;
                    // A lost answer is fine: the order shows the job once it has started.
                    if let Err(err) = result
                        && err.code != "OFFLINE"
                    {
                        let _ = this.update(cx, |this, cx| {
                            if should_apply_payment_reply(
                                this.epoch(),
                                epoch,
                                this.waiting.as_ref().map(|o| o.order_id.as_str()),
                                &order,
                            ) {
                                this.waiting = None;
                                this.failed(err, cx);
                                cx.notify();
                            }
                        });
                        return;
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                if should_apply_payment_reply(
                    this.epoch(),
                    epoch,
                    this.waiting.as_ref().map(|o| o.order_id.as_str()),
                    &order,
                ) {
                    this.waiting = None;
                    this.error = Some(
                        "No payment seen yet. If you paid, look under Models in a few minutes.".into(),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn job_started(&mut self, job: String, cx: &mut Context<Self>) {
        self.waiting = None;
        self.recipe = None;
        self.file = None;
        self.quote = None;
        self.page = Page::Models;
        self.open_job(job, cx);
    }

    fn train(&self, cx: &mut Context<Self>) -> Div {
        let Some(recipe) = &self.recipe else {
            let list = card().flex().flex_col().gap(px(8.)).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(title("What should your model do?"))
                    .child(
                        link("open-assistant", "Ask the assistant").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.show(Page::Assistant, cx);
                            },
                        )),
                    ),
            );
            let mut grid = div().flex().flex_wrap().gap(px(8.));
            for (i, recipe) in self.recipes.iter().enumerate() {
                let chosen = recipe.clone();
                grid = grid.child(
                    div()
                        .id(("recipe", i))
                        .flex_grow(1.)
                        .flex_basis(px(360.))
                        .p(px(12.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(rgb(border_color()))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(surface_color())))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(SharedString::from(recipe.title.clone())),
                        )
                        .child(small(recipe.quality_terms.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose(chosen.clone());
                            cx.notify();
                        })),
                );
            }
            let mut how = list.child(grid).child(title("How it works").mt(px(8.)));
            for line in [
                "1. Bring 100 or more examples, each with the right answer.",
                "2. See the price and pay. The money is held, not spent.",
                "3. Idle computers train your model. If one stops, the next carries on.",
                "4. Separate checkers test it. If it misses the bar, you get everything back.",
            ] {
                how = how.child(small(line));
            }
            return how;
        };

        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .child(title(recipe.title.clone()))
            .child(link("back", "Back").on_click(cx.listener(|this, _, _, cx| this.back(cx))));

        if let Some(quote) = &self.quote {
            return self.price(heading, quote, cx);
        }

        let mut step = card()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(heading)
            .child(small(format!(
                "A CSV file with the columns \"{}\" and \"{}\". At least 20 rows are kept back to test the model.",
                recipe.columns.input, recipe.columns.answer
            )));
        if !recipe.labels.is_empty() {
            step = step.child(small(format!("Answers: {}.", recipe.labels.join(", "))));
        }
        step = step.child(
            quiet("choose-file", "Choose CSV file")
                .on_click(cx.listener(|this, _, _, cx| this.pick_file(cx))),
        );
        if recipe.recipe_id == "ticket-sorter-hinglish" {
            step = step.child(
                quiet("sample", "Try with sample data")
                    .on_click(cx.listener(|this, _, _, cx| this.use_sample(cx))),
            );
        }
        step = step.child(quiet("type", "Type them here").on_click(cx.listener(
            |this, _, _, cx| {
                this.typing = !this.typing;
                cx.notify();
            },
        )));
        if self.typing {
            let count = self.typed.len();
            step = step
                .child(self.example.clone())
                .child(self.example_answer.clone())
                .child(
                    quiet("add-example", "Add this example")
                        .on_click(cx.listener(|this, _, _, cx| this.add_example(cx))),
                )
                .child(small(say(
                    format!("{count} added. Every fifth one is kept for the test; 100 give the 20 it needs."),
                    format!("{count} जोड़े गए। हर पाँचवाँ टेस्ट के लिए रखा जाता है; 100 से ज़रूरी 20 बनते हैं।"),
                )));
            if count > 0 {
                step = step.child(
                    quiet("use-typed", "Use these examples")
                        .on_click(cx.listener(|this, _, _, cx| this.use_typed(cx))),
                );
            }
        }
        let Some(file) = &self.file else { return step };
        step = step
            .child(small({
                let (name, train, test) = (
                    &file.name,
                    file.original.train.len(),
                    file.original.test.len(),
                );
                let removed: usize = file.removed.values().sum();
                say(
                    if self.keep_original {
                        format!("{name}: {train} training rows, {test} test rows. Original file selected — {removed} personal details will be kept.")
                    } else {
                        format!("{name}: {train} training rows, {test} test rows. {removed} personal details removed on this PC.")
                    },
                    if self.keep_original {
                        format!("{name}: {train} ट्रेनिंग पंक्तियाँ, {test} टेस्ट पंक्तियाँ। मूल फ़ाइल चुनी गई — {removed} निजी जानकारियाँ साथ भेजी जाएँगी।")
                    } else {
                        format!("{name}: {train} ट्रेनिंग पंक्तियाँ, {test} टेस्ट पंक्तियाँ। इसी PC पर {removed} निजी जानकारियाँ हटाईं।")
                    },
                )
            }))
            .children(file.problems.iter().map(|p| alert(p.clone())));
        if !file.problems.is_empty() {
            return step;
        }
        if !file.removed.is_empty() {
            step = step.child(
                link(
                    "keep",
                    if self.keep_original {
                        "☑ Upload the file as it is, with personal details"
                    } else {
                        "☐ Upload the file as it is, with personal details"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.keep_original = !this.keep_original;
                    cx.notify();
                })),
            );
        }
        if let Some(gate) = self.gate(cx) {
            return step.child(gate);
        }
        // What would leave this PC, to look through before it does.
        let sent = if self.keep_original {
            &file.original
        } else {
            &file.cleaned
        };
        let mut preview = div()
            .p(px(10.))
            .rounded(px(10.))
            .bg(rgb(surface_color()))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(title("What is sent"))
            .child(small(if self.keep_original {
                "The original file will be uploaded as it is, including any personal details."
            } else {
                "Personal details are removed on this PC. Unusual names can be missed, so look through the rows."
            }));
        if !self.keep_original && !file.removed.is_empty() {
            let kinds: Vec<String> = file
                .removed
                .iter()
                .map(|(kind, n)| format!("[{kind}] × {n}"))
                .collect();
            preview = preview.child(small(kinds.join("   ")));
        }
        // Rows where something was taken out come first.
        let mut rows: Vec<&platform::Row> = sent.train.iter().chain(&sent.test).collect();
        rows.sort_by_key(|row| !row.values().any(|v| v.contains('[')));
        for row in rows.iter().take(8) {
            let part = |column: &str| row.get(column).cloned().unwrap_or_default();
            preview = preview.child(small(format!(
                "{}  →  {}",
                part(&recipe.columns.input),
                part(&recipe.columns.answer)
            )));
        }
        if rows.len() > 8 {
            let more = rows.len() - 8;
            preview = preview.child(small(say(
                format!("…and {more} more"),
                format!("…और {more}"),
            )));
        }
        step = step.child(preview);
        step.child(
            primary("price", "Upload and see the price")
                .on_click(cx.listener(|this, _, _, cx| this.get_price(cx))),
        )
    }

    fn price(&self, heading: Div, quote: &Quote, cx: &mut Context<Self>) -> Div {
        let mut step = card()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(heading)
            .child(
                div()
                    .font_family("Georgia")
                    .text_size(px(32.))
                    .child(SharedString::from(platform::rupees(quote.total_paise))),
            )
            .child(small(format!(
                "Training {} + GST {}. About {:.0} minutes.",
                platform::rupees(quote.training_paise),
                platform::rupees(quote.gst_paise),
                quote.eta_minutes
            )))
            .child(small(quote.refund_policy.clone()));
        if quote.prices_provisional {
            step = step.child(small("These prices are provisional."));
        }
        if let Some(order) = &self.waiting {
            return step.child(small(format!(
                "Pay {} in the Razorpay window that opened. Training starts here by itself.",
                platform::rupees(order.amount_paise)
            )));
        }
        step.child(small("Payments are in test mode: no real money moves."))
            .child(
                primary("pay", "Pay and train")
                    .on_click(cx.listener(|this, _, _, cx| this.pay(cx))),
            )
            .child(
                quiet("new-price", "Get a new price")
                    .on_click(cx.listener(|this, _, _, cx| this.new_price(cx))),
            )
    }

    // ---- models and jobs ----

    fn load_jobs(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org() else { return };
        self.run(
            "Loading your models…",
            cx,
            move |c| c.jobs(&org),
            |this, jobs, _| this.jobs = jobs,
        );
    }

    /// Shows one job and keeps it up to date until it ends.
    fn open_job(&mut self, job: String, cx: &mut Context<Self>) {
        self.watching += 1;
        let watching = self.watching;
        self.job = None;
        self.answer = None;
        let client = self.client.clone();
        self.busy = Some("Loading the job…");
        cx.spawn(async move |this, cx| {
            loop {
                let (c, id) = (client.clone(), job.clone());
                let result = cx
                    .background_executor()
                    .spawn(async move { c.job(&id) })
                    .await;
                let more = this.update(cx, |this, cx| {
                    if this.watching != watching {
                        return false;
                    }
                    this.busy = None;
                    let more = match result {
                        Ok(mut found) => {
                            if found.job_id.is_empty() {
                                found.job_id = job.clone();
                            }
                            let more =
                                !found.finished() || found.serving.as_deref() == Some("pending");
                            this.job = Some(found);
                            more
                        }
                        Err(err) => {
                            let retry = err.status == 0;
                            this.failed(err, cx);
                            retry
                        }
                    };
                    cx.notify();
                    more
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(5)).await;
            }
        })
        .detach();
        cx.notify();
    }

    fn close_job(&mut self, cx: &mut Context<Self>) {
        self.watching += 1;
        self.job = None;
        self.busy = None;
        self.load_jobs(cx);
        cx.notify();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.job.as_ref().map(|j| j.id().to_string()) else {
            return;
        };
        self.run(
            "Downloading…",
            cx,
            move |c| c.download(&id),
            |this, path, cx| this.saved(path, cx),
        );
    }

    fn invoice(&mut self, cx: &mut Context<Self>) {
        let order = self
            .job
            .as_ref()
            .and_then(|j| j.payment.as_ref())
            .map(|p| p.order_id.clone());
        let (Some(org), Some(order)) = (self.org(), order) else {
            return;
        };
        self.run(
            "Downloading…",
            cx,
            move |c| c.invoice(&org, &order),
            |this, path, cx| this.saved(path, cx),
        );
    }

    pub fn saved(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.note = Some(say(
            format!("Saved to {}", path.display()),
            format!("यहाँ सेव हुआ: {}", path.display()),
        ));
        cx.reveal_path(&path);
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let question = Self::text(&self.question, cx);
        let (Some(org), Some(job)) = (self.org(), &self.job) else {
            return;
        };
        if question.is_empty() {
            self.error = Some("Type a question first.".into());
            return cx.notify();
        }
        let mode = job.serving_key.clone().unwrap_or_else(|| "test".into());
        let model = job.id().to_string();
        let prompt = platform::model_prompt(job.recipe_id.as_deref(), &question);
        let held = self
            .key
            .clone()
            .filter(|(o, _, _, m)| *o == org && *m == mode);
        let session_keys = Arc::clone(&self.session_keys);
        let started_epoch = self.epoch();
        let revoke_client = self.client.snapshot_client();
        self.run(
            "Asking…",
            cx,
            move |c| {
                let key = match held {
                    Some(key) => key,
                    None => {
                        let (id, secret) = c.make_predict_key(&org, &mode)?;
                        // Register right away so sign-out revokes it; if sign-out already ran,
                        // revoke it here instead of using it.
                        let kept = session_keys
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .register(started_epoch, org.clone(), id.clone());
                        if !kept {
                            let _ = revoke_client.revoke_key(&org, &id);
                            return Err(ApiError::local("Signed out."));
                        }
                        (org, id, secret, mode)
                    }
                };
                // The key is kept even when the question fails, so it isn't made again.
                let answer = c.predict(&model, &key.2, &prompt);
                Ok((key, answer))
            },
            |this, (key, answer), _| {
                this.key = Some(key);
                match answer {
                    Ok(text) => this.answer = Some(text),
                    Err(err) => this.error = Some(err.message),
                }
            },
        );
    }

    fn models(&self, cx: &mut Context<Self>) -> Div {
        if let Some(job) = &self.job {
            return self.one_job(job, cx);
        }
        let mut list = card().flex().flex_col().gap(px(8.)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(title("Your models and jobs"))
                .child(
                    link("reload", "Refresh")
                        .on_click(cx.listener(|this, _, _, cx| this.load_jobs(cx))),
                ),
        );
        if self.jobs.is_empty() && self.busy.is_none() {
            list = list.child(small("Nothing yet. Train your first model."));
        }
        for (i, job) in self.jobs.iter().enumerate() {
            let id = job.id().to_string();
            list = list.child(
                div()
                    .id(("job", i))
                    .p(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(border_color()))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(surface_color())))
                    .flex()
                    .justify_between()
                    .child(SharedString::from(
                        job.recipe_title.clone().unwrap_or_else(|| "Model".into()),
                    ))
                    .child(small(stage_words(&job.stage)))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_job(id.clone(), cx))),
            );
        }
        list
    }

    fn one_job(&self, job: &Job, cx: &mut Context<Self>) -> Div {
        let mut view = card()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(title(
                        job.recipe_title.clone().unwrap_or_else(|| "Model".into()),
                    ))
                    .child(
                        link("all-jobs", "All models")
                            .on_click(cx.listener(|this, _, _, cx| this.close_job(cx))),
                    ),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(stage_words(&job.stage)),
            );
        if let Some(total) = job.total_steps.filter(|t| *t > 0) {
            let part = (job.steps_done as f32 / total as f32).min(1.);
            view = view
                .child(progress(part))
                .child(small(format!("{} of {total} steps", job.steps_done)));
        }
        if job.moved_devices > 0 {
            view = view.child(small(format!(
                "The work carried on on another device {} time(s).",
                job.moved_devices
            )));
        }
        if let Some(quality) = &job.quality {
            view = view.child(small(match quality.score {
                Some(score) => format!(
                    "Quality {:.0}% (needed {:.0}%).",
                    score * 100.,
                    quality.floor * 100.
                ),
                None => format!("Needs {:.0}% to pass.", quality.floor * 100.),
            }));
        }
        if job.payment.as_ref().is_some_and(|p| p.status != "CREATED") {
            view = view.child(
                quiet("invoice", "Get the invoice")
                    .on_click(cx.listener(|this, _, _, cx| this.invoice(cx))),
            );
        }
        if !job.model_ready {
            return view;
        }
        view = view.child(
            primary("download", "Download model")
                .on_click(cx.listener(|this, _, _, cx| this.download(cx))),
        );
        match job.serving.as_deref() {
            Some("pending") => view.child(small("Getting the model ready to answer questions…")),
            Some("unavailable") => view.child(small(
                "This model can't be asked questions here. Download it.",
            )),
            _ => {
                view = view
                    .child(title("Try it"))
                    .child(self.question.clone())
                    .child(quiet("ask", "Ask").on_click(cx.listener(|this, _, _, cx| this.ask(cx))))
                    .child(small(
                        "The first question makes an API key in your account that can only ask models. \
                         Signing out removes it.",
                    ));
                if let Some(answer) = &self.answer {
                    view = view.child(
                        div()
                            .p(px(10.))
                            .rounded(px(12.))
                            .bg(rgb(surface_color()))
                            .child(SharedString::from(answer.clone())),
                    );
                }
                view
            }
        }
    }
}

fn stage_words(stage: &str) -> &'static str {
    match stage {
        "starting" => "Starting",
        "training" => "Training",
        "checking" => "Checking quality",
        "passed" => "Ready",
        "refunded" => "Missed the bar — refunded",
        "cancelled" => "Cancelled",
        _ => "In progress",
    }
}

impl Render for Hub {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Choosing a task and a file needs no account; Train asks only before uploading.
        let gate = match self.page {
            Page::Train => None,
            _ => self.gate(cx),
        };
        let body = match (gate, self.page) {
            (Some(gate), _) => gate,
            (None, Page::Assistant) => self.assistant(cx),
            (None, Page::Train) => self.train(cx),
            (None, Page::Models) => self.models(cx),
            (None, Page::Account) => match &self.me {
                Some(me) => self.account(me, cx),
                None => self.sign_in_card(cx),
            },
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(10.))
            .children(self.error.clone().map(alert))
            .children(self.busy.map(small))
            .children(self.note.clone().map(small))
            .child(body.flex_1())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_reply_after_sign_out_is_ignored() {
        assert!(should_apply_reply(3, 3));
        assert!(!should_apply_reply(4, 3));

        assert!(should_apply_payment_reply(3, 3, Some("ord_1"), "ord_1"));
        assert!(!should_apply_payment_reply(4, 3, Some("ord_1"), "ord_1"));
        assert!(!should_apply_payment_reply(3, 3, Some("ord_2"), "ord_1"));
        assert!(!should_apply_payment_reply(3, 3, None, "ord_1"));
    }

    #[test]
    fn prediction_key_registers_only_for_the_same_account_generation() {
        let mut keys = SessionKeys::default();
        assert!(keys.register(0, "org_1".into(), "key_1".into()));
        assert_eq!(keys.keys, vec![("org_1".into(), "key_1".into())]);

        let drained = keys.reset();
        assert_eq!(drained, vec![("org_1".into(), "key_1".into())]);
        assert!(keys.keys.is_empty());
        assert_eq!(keys.epoch, 1);

        // A key created by the old account after sign-out must not be kept under the new account.
        assert!(!keys.register(0, "org_1".into(), "key_late".into()));
        assert!(keys.keys.is_empty());

        // A key created by the new account is kept.
        assert!(keys.register(1, "org_2".into(), "key_2".into()));
        assert_eq!(keys.keys, vec![("org_2".into(), "key_2".into())]);
    }
}
