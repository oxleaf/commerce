//! Site overrides may change the presentation. Addressing and access stay with Commerce.

use std::collections::{BTreeMap, BTreeSet};

use super::{MailContent, MailData, MailKind, StatusPage, status, templates};
use crate::markets::{CommerceBuilder, CommerceSettings};

type MailView = fn(&MailData) -> MailContent;
type PageView = fn(&StatusPage) -> String;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preferences {
    disabled: BTreeMap<String, BTreeSet<MailKind>>,
    messages: BTreeMap<String, BTreeMap<MailKind, MailView>>,
    pages: BTreeMap<String, PageView>,
}

impl Preferences {
    pub(crate) fn sites(&self) -> impl Iterator<Item = &String> {
        self.disabled
            .keys()
            .chain(self.messages.keys())
            .chain(self.pages.keys())
    }
}

impl CommerceBuilder {
    /// Enable or disable a message on one order site. Both kinds default to enabled.
    pub fn order_mail_enabled(&mut self, site: &str, kind: MailKind, enabled: bool) -> &mut Self {
        let disabled = self.order_mail.disabled.entry(site.to_owned()).or_default();
        if enabled {
            disabled.remove(&kind);
        } else {
            disabled.insert(kind);
        }
        self
    }

    /// Replace the subject, HTML and text of this message on one site. Escape dynamic
    /// values in the HTML and keep the private link out of external content.
    pub fn order_mail_view(
        &mut self,
        site: &str,
        kind: MailKind,
        view: fn(&MailData) -> MailContent,
    ) -> &mut Self {
        self.order_mail
            .messages
            .entry(site.to_owned())
            .or_default()
            .insert(kind, view);
        self
    }

    /// Replace a site's private status HTML. Use the supplied nonce for local styles
    /// and scripts. The payment URL accepts only a protected POST.
    pub fn order_status_view(&mut self, site: &str, view: fn(&StatusPage) -> String) -> &mut Self {
        self.order_mail.pages.insert(site.to_owned(), view);
        self
    }
}

impl CommerceSettings {
    pub(crate) fn mail_enabled(&self, site: &str, kind: MailKind) -> bool {
        self.order_mail
            .disabled
            .get(site)
            .is_none_or(|kinds| !kinds.contains(&kind))
    }

    pub(crate) fn render_mail(&self, site: &str, data: &MailData) -> MailContent {
        let view = self
            .order_mail
            .messages
            .get(site)
            .and_then(|views| views.get(&data.kind))
            .copied()
            .unwrap_or(templates::render);
        view(data)
    }

    pub(crate) fn render_status(&self, site: &str, page: &StatusPage) -> String {
        let view = self
            .order_mail
            .pages
            .get(site)
            .copied()
            .unwrap_or(status::render);
        view(page)
    }
}
