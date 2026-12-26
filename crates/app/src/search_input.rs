//! I campi "cerca" e "sostituisci" con le opzioni, comuni alla barra dell'editor e al
//! pannello del progetto.

use developme_core::{Document, Query, SearchOptions, literal};
use gpui::{
    Context, Entity, EventEmitter, SharedString, Subscription, Window, div, prelude::*, px,
};

use crate::{
    docks::hint,
    editor::Editor,
    icons,
    settings::Settings,
    theme,
    widgets::{field, icon_button},
};

/// Altezza di una riga della barra, comune ai pulsanti che le stanno accanto.
pub const ROW: gpui::Pixels = px(28.);

/// È cambiato il testo cercato o un'opzione.
pub struct SearchChanged;

pub struct SearchInput {
    /// Distingue nei test i campi della barra da quelli del pannello.
    prefix: &'static str,
    query: Entity<Editor>,
    replacement: Entity<Editor>,
    pub options: SearchOptions,
    /// Mostra anche il campo "sostituisci".
    pub replacing: bool,
    text: String,
    _changed: Subscription,
}

impl EventEmitter<SearchChanged> for SearchInput {}

impl SearchInput {
    pub fn new(prefix: &'static str, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| Editor::field("", cx));
        let changed = cx.observe(&query, |this, query, cx| {
            let text = query.read(cx).document.text();
            if text != this.text {
                this.text = text;
                cx.emit(SearchChanged);
            }
        });
        Self {
            prefix,
            query,
            replacement: cx.new(|cx| Editor::field("", cx)),
            options: SearchOptions::default(),
            replacing: false,
            text: String::new(),
            _changed: changed,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn query(&self) -> Result<Option<Query>, String> {
        Query::new(&self.text, self.options)
    }

    pub fn replacement(&self, cx: &gpui::App) -> String {
        self.replacement.read(cx).document.text()
    }

    pub fn is_replacement_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.replacing && self.replacement.read(cx).focus.is_focused(window)
    }

    /// Porta il cursore nel campo, con `selected` o con il testo di prima già selezionato.
    pub fn focus(&mut self, selected: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.options;
        self.query.update(cx, |query, cx| {
            if let Some(selected) = selected {
                query.set_document(Document::new(&literal(selected, options)), window, cx);
            }
            query.document.select_all();
            cx.notify();
        });
        window.focus(&self.query.read(cx).focus.clone(), cx);
    }

    /// Tab passa da un campo all'altro.
    pub fn next_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.replacing && !self.is_replacement_focused(window, cx) {
            true => &self.replacement,
            false => &self.query,
        };
        window.focus(&next.read(cx).focus.clone(), cx);
    }

    fn toggle(&mut self, change: fn(&mut SearchOptions), cx: &mut Context<Self>) {
        change(&mut self.options);
        cx.emit(SearchChanged);
        cx.notify();
    }
}

/// Gli interruttori: nome per i test, simbolo, spiegazione, valore, cambio.
type Switch = (
    &'static str,
    &'static str,
    &'static str,
    bool,
    fn(&mut SearchOptions),
);

impl Render for SearchInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let height = cx.global::<Settings>().preferences().editor_line_height() + px(6.);
        let options = self.options;
        let switches: [Switch; 4] = [
            (
                "case",
                "Aa",
                "Distingui maiuscole e minuscole",
                options.case_sensitive,
                |options| options.case_sensitive ^= true,
            ),
            (
                "word",
                "W",
                "Solo parole intere",
                options.whole_word,
                |options| options.whole_word ^= true,
            ),
            (
                "regex",
                ".*",
                "Espressione regolare",
                options.regex,
                |options| options.regex ^= true,
            ),
            (
                "fuzzy",
                "≈",
                "Approssimata: ignora gli accenti e ammette piccoli errori",
                options.fuzzy,
                |options| options.fuzzy ^= true,
            ),
        ];
        let switches = switches.map(|(name, symbol, explanation, active, change)| {
            let selector = format!("{}-{name}", self.prefix);
            // Le due si escludono: finché una è accesa, l'altra non si può premere.
            let blocked = name == "regex" && options.fuzzy || name == "fuzzy" && options.regex;
            let explanation = match name {
                "regex" if blocked => "Non si combina con la ricerca approssimata: spegni ≈",
                "fuzzy" if blocked => "Non si combina con le espressioni regolari: spegni .*",
                _ => explanation,
            };
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(|| selector)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(4.))
                .text_size(px(12.))
                .tooltip(hint(explanation.into()))
                .child(symbol)
                .map(|button| match (blocked, active) {
                    (true, _) => button.text_color(colors.muted).opacity(0.35),
                    (false, true) => button.bg(colors.accent).text_color(colors.on_accent()),
                    (false, false) => button
                        .text_color(colors.muted)
                        .hover(move |button| button.bg(colors.pressed())),
                })
                .when(!blocked, |button| {
                    button
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(change, cx)))
                })
        });
        let chevron = match self.replacing {
            true => icons::CHEVRON_DOWN,
            false => icons::CHEVRON_RIGHT,
        };
        let selector = format!("{}-more", self.prefix);
        let more = icon_button("more", chevron, colors.muted, 24., colors)
            .debug_selector(|| selector)
            .tooltip(hint("Sostituisci".into()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.replacing ^= true;
                cx.notify();
            }));
        let row = || div().flex().items_center().gap_1().h(height.max(ROW));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                row()
                    .child(more)
                    .child(
                        field(&self.query, colors, window, cx)
                            .flex_1()
                            .min_w_0()
                            .h(height),
                    )
                    .children(switches),
            )
            .when(self.replacing, |fields| {
                fields.child(
                    row()
                        .child(div().flex_none().w(px(24.)))
                        .child(
                            field(&self.replacement, colors, window, cx)
                                .flex_1()
                                .min_w_0()
                                .h(height),
                        )
                        // Allinea il campo a quello sopra.
                        .child(
                            div()
                                .flex_none()
                                .w(px(108.))
                                .truncate()
                                .text_size(px(11.))
                                .text_color(colors.muted)
                                .child(match options.regex {
                                    true => "$1 ${nome} $$",
                                    false => "",
                                }),
                        ),
                )
            })
    }
}
