//! The Account screen: team, API keys, plan and the user's own data.

use gpui::{ClipboardItem, Context, Div, SharedString, div, prelude::*, px, rgb};

use crate::i18n::say;
use crate::pages::Hub;
use crate::platform::{ApiKey, Me, Member, Plan};
use crate::ui::*;

#[derive(Default)]
pub struct Details {
    members: Vec<Member>,
    keys: Vec<ApiKey>,
    plans: Vec<Plan>,
    plan: String,
}

impl Hub {
    pub fn load_account(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org() else { return };
        self.run(
            "Loading…",
            cx,
            move |c| {
                // A plain member may not be allowed to see all of these, so each is asked on its own.
                Ok(Details {
                    members: c.members(&org)?,
                    keys: c.keys(&org).unwrap_or_default(),
                    plans: c.plans().unwrap_or_default(),
                    plan: c.plan(&org).unwrap_or_default(),
                })
            },
            |this, details, _| this.details = details,
        );
    }

    fn invite(&mut self, cx: &mut Context<Self>) {
        let email = Self::text(&self.invite_box, cx);
        let Some(org) = self.org() else { return };
        if !email.contains('@') {
            self.error = Some("Type the email address to invite.".into());
            return cx.notify();
        }
        Self::clear(&self.invite_box, cx);
        self.run(
            "Sending the invite…",
            cx,
            move |c| c.invite(&org, &email),
            |this, (), cx| this.load_account(cx),
        );
    }

    /// Removing and revoking take two presses: the first only asks.
    fn confirmed(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if self.confirm.as_deref() == Some(id) {
            self.confirm = None;
            return true;
        }
        self.confirm = Some(id.to_string());
        cx.notify();
        false
    }

    fn remove_member(&mut self, user: String, cx: &mut Context<Self>) {
        let Some(org) = self.org() else { return };
        if !self.confirmed(&user, cx) {
            return;
        }
        self.run(
            "Removing…",
            cx,
            move |c| c.remove_member(&org, &user),
            |this, (), cx| this.load_account(cx),
        );
    }

    fn make_key(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org() else { return };
        self.run(
            "Making the key…",
            cx,
            move |c| c.make_key(&org),
            |this, secret, cx| {
                this.new_key = Some(secret);
                this.load_account(cx);
            },
        );
    }

    fn revoke(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(org) = self.org() else { return };
        if !self.confirmed(&key, cx) {
            return;
        }
        self.run(
            "Revoking…",
            cx,
            move |c| {
                c.revoke_key(&org, &key);
                Ok(())
            },
            |this, (), cx| this.load_account(cx),
        );
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        self.run(
            "Getting your data…",
            cx,
            |c| c.export_data(),
            |this, path, cx| this.saved(path, cx),
        );
    }

    fn delete_account(&mut self, cx: &mut Context<Self>) {
        if Self::text(&self.delete_box, cx) != "DELETE" {
            self.error = Some("Type DELETE in the box first.".into());
            return cx.notify();
        }
        Self::clear(&self.delete_box, cx);
        self.run(
            "Deleting…",
            cx,
            |c| c.delete_me(),
            |this, (), _| this.forget(),
        );
    }

    pub fn account(&self, me: &Me, cx: &mut Context<Self>) -> Div {
        let who = card()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(title("Account"))
            .child(SharedString::from(
                me.email.clone().unwrap_or_else(|| "Signed in".into()),
            ))
            .children(
                me.orgs
                    .first()
                    .map(|o| small(say(format!("Team: {}", o.name), format!("टीम: {}", o.name)))),
            )
            .child(
                quiet("sign-out", "Sign out")
                    .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
            );

        let mut team = card().flex().flex_col().gap(px(8.)).child(title("Team"));
        for (i, member) in self.details.members.iter().enumerate() {
            let id = member.user_id.clone();
            let asking = self.confirm.as_deref() == Some(id.as_str());
            let mine = me.email.is_some() && member.email == me.email;
            let mut who = member.email.clone().unwrap_or_else(|| "—".into());
            who = format!("{who} · {}", member.role);
            if member.status.as_deref() == Some("invited") {
                who.push_str(" · invited");
            }
            team = team.child(row().child(small(who)).when(!mine, |d| {
                d.child(
                    link(
                        ("remove", i),
                        if asking {
                            "Tap again to remove"
                        } else {
                            "Remove"
                        },
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.remove_member(id.clone(), cx)),
                    ),
                )
            }));
        }
        team = team.child(self.invite_box.clone()).child(
            quiet("invite", "Invite").on_click(cx.listener(|this, _, _, cx| this.invite(cx))),
        );

        let mut keys = card()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(title("API keys"));
        if let Some(secret) = self.new_key.clone() {
            let copy = secret.clone();
            keys = keys
                .child(small("Copy it now. It is shown only this once."))
                .child(
                    div()
                        .p(px(10.))
                        .rounded(px(10.))
                        .bg(rgb(SURFACE_2))
                        .font_family("Consolas")
                        .text_size(px(12.))
                        .child(SharedString::from(secret)),
                )
                .child(
                    quiet("copy-key", "Copy").on_click(cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                    })),
                );
        }
        if self.details.keys.is_empty() {
            keys = keys.child(small("No keys yet."));
        }
        for (i, key) in self.details.keys.iter().enumerate() {
            let id = key.key_id.clone();
            let asking = self.confirm.as_deref() == Some(id.as_str());
            keys = keys.child(
                row()
                    .child(small(format!(
                        "{} · {} · {}…",
                        key.name, key.mode, key.prefix
                    )))
                    .child(
                        link(
                            ("revoke", i),
                            if asking {
                                "Tap again to revoke"
                            } else {
                                "Revoke"
                            },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.revoke(id.clone(), cx))),
                    ),
            );
        }
        keys = keys.child(
            quiet("make-key", "Make a test key")
                .on_click(cx.listener(|this, _, _, cx| this.make_key(cx))),
        );

        let mut plans = card().flex().flex_col().gap(px(8.)).child(title("Plan"));
        for plan in &self.details.plans {
            let mine = plan.id == self.details.plan;
            let heading = match plan.monthly_total_paise {
                0 => plan.name.clone(),
                paise => format!("{} · {} a month", plan.name, crate::platform::rupees(paise)),
            };
            plans = plans.child(
                div()
                    .p(px(8.))
                    .rounded(px(10.))
                    .when(mine, |d| d.bg(rgb(ACCENT_SOFT)))
                    .child(SharedString::from(heading))
                    .child(small(format!(
                        "Jobs: {} · answers a month: {} · people: {}",
                        plan.jobs_included, plan.requests_included, plan.seats
                    ))),
            );
        }

        let data = card()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(title("Your data"))
            .child(
                quiet("export", "Get a copy of my data")
                    .on_click(cx.listener(|this, _, _, cx| this.export(cx))),
            )
            .child(small(
                "This removes your account for good. Type DELETE, then press the button.",
            ))
            .child(self.delete_box.clone())
            .child(
                quiet("delete-me", "Delete my account")
                    .text_color(rgb(DANGER))
                    .on_click(cx.listener(|this, _, _, cx| this.delete_account(cx))),
            );

        column()
            .child(who)
            .child(team)
            .child(keys)
            .child(plans)
            .child(data)
    }
}

fn row() -> Div {
    div().flex().items_center().justify_between().gap(px(8.))
}
