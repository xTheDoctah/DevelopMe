//! La finestra che scarica un JDK, Node o npm: versione, distributore, posizione.

use std::path::PathBuf;

use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    PathPromptOptions, ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*, px,
    relative,
};

use crate::{
    commands::{Indent, Newline, Outdent},
    creation::{self, Job, Progress},
    dropdown::{Dropdown, Picked, Row},
    editor::Editor,
    new_project::absolute_place,
    sdk::{Installed, Kind, Sdks, numbers, split_prefix},
    sdk_catalog::{self, Catalog, Offer, folder_name},
    sdk_store,
    settings::Settings,
    theme::{self, Colors},
    widgets::{button, field, popup, primary_button},
};

pub enum SdkDialogEvent {
    Closed,
    Installed(Installed),
}

enum State {
    Loading { _job: Job, _reading: Task<()> },
    Failed(String),
    Ready(Catalog),
}

pub struct SdkDialog {
    pub kind: Kind,
    sdks: Sdks,
    /// La versione per cui si è aperta la finestra.
    wanted: Option<String>,
    state: State,
    pub versions: Entity<Dropdown>,
    pub vendors: Entity<Dropdown>,
    pub place: Entity<Editor>,
    running: Option<(Job, Task<()>)>,
    status: Option<String>,
    error: Option<String>,
    form_scroll: ScrollHandle,
    _picked: [Subscription; 2],
}

impl EventEmitter<SdkDialogEvent> for SdkDialog {}

/// La percentuale in fondo a una riga di `curl`, come `####   45,3%`.
fn percent(line: &str) -> Option<f32> {
    let number = line.split_whitespace().last()?.strip_suffix('%')?;
    let number: f32 = number.replace(',', ".").parse().ok()?;
    Some(number.clamp(0., 100.))
}

impl SdkDialog {
    pub fn new(kind: Kind, wanted: Option<String>, sdks: Sdks, cx: &mut Context<Self>) -> Self {
        let versions = cx.new(|cx| Dropdown::new("sdk-version", cx));
        let vendors = cx.new(|cx| Dropdown::new("sdk-vendor", cx));
        let picked = [
            cx.subscribe(&versions, |this, _, _: &Picked, cx| {
                this.error = None;
                this.show_vendors(cx);
            }),
            cx.subscribe(&vendors, |this, _, _: &Picked, cx| {
                this.error = None;
                cx.notify();
            }),
        ];
        cx.on_app_quit(|this, _| {
            if let Some((job, _)) = this.running.take() {
                job.abort();
            }
            if let State::Loading { _job: job, .. } = &this.state {
                job.abort();
            }
            async {}
        })
        .detach();
        let place = sdks.place(kind).display().to_string();
        let mut this = Self {
            kind,
            sdks,
            wanted,
            state: State::Failed(String::new()),
            versions,
            vendors,
            place: cx.new(|cx| Editor::field(&place, cx)),
            running: None,
            status: None,
            error: None,
            form_scroll: ScrollHandle::new(),
            _picked: picked,
        };
        this.load(cx);
        this
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        matches!(self.state, State::Ready(_))
    }

    /// L'errore da mostrare, di qualunque passo.
    pub fn problem(&self) -> Option<&str> {
        match (&self.error, &self.state) {
            (Some(error), _) => Some(error),
            (None, State::Failed(error)) => Some(error),
            _ => None,
        }
    }

    // --- Elenco ---

    fn load(&mut self, cx: &mut Context<Self>) {
        let (sites, kind) = (self.sdks.sites.clone(), self.kind);
        let (job, events) =
            creation::spawn(move |control| sdk_catalog::catalog(control, &sites, kind));
        let reading = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let updated = this.update(cx, |this, cx| {
                    match event {
                        Progress::Text(text) => this.status = Some(text),
                        Progress::Finished(result) => {
                            this.status = None;
                            let state = match result {
                                Ok(catalog) => State::Ready(catalog),
                                Err(error) => {
                                    State::Failed(format!("Elenco non disponibile: {error}"))
                                }
                            };
                            let old = std::mem::replace(&mut this.state, state);
                            // Contiene l'attività che sta girando.
                            if let State::Loading { _reading, .. } = old {
                                _reading.detach();
                            }
                            this.show_versions(cx);
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        self.error = None;
        self.state = State::Loading {
            _job: job,
            _reading: reading,
        };
        cx.notify();
    }

    fn show_versions(&mut self, cx: &mut Context<Self>) {
        let State::Ready(catalog) = &self.state else {
            return;
        };
        let wanted = self.wanted.as_deref();
        let suggested = catalog.suggested(self.kind, wanted);
        let value = suggested.map(|offer| self.version_value(offer));
        let rows = self.version_rows(catalog, suggested);
        let value = value.unwrap_or_default();
        self.versions
            .update(cx, |versions, cx| versions.show(rows, &value, cx));
        self.show_vendors(cx);
    }

    /// Per Java si sceglie la generazione, e poi il distributore; per gli altri la versione.
    fn version_value(&self, offer: &Offer) -> String {
        match self.kind {
            Kind::Java => offer.major.to_string(),
            _ => offer.version.clone(),
        }
    }

    fn version_rows(&self, catalog: &Catalog, suggested: Option<&Offer>) -> Vec<Row> {
        let lts = |offer: &Offer| if offer.lts { "LTS" } else { "" };
        let mut first: Vec<Row> = Vec::new();
        let mut majors = Vec::new();
        let mut others = Vec::new();
        for offer in &catalog.offers {
            let row = Row::choice(
                self.version_value(offer),
                self.version_value(offer),
                lts(offer),
            );
            match majors.contains(&offer.major) {
                false => {
                    majors.push(offer.major);
                    first.push(row);
                }
                true if self.kind == Kind::Java => {}
                // Quelle prima, ma solo delle generazioni recenti: sono centinaia.
                true if majors.len() <= 4 || Some(offer) == suggested => others.push(row),
                true => {}
            }
        }
        if let Some(other) = others.first_mut() {
            other.apart = true;
        }
        first.extend(others);
        first
    }

    fn show_vendors(&mut self, cx: &mut Context<Self>) {
        let version = self.versions.read(cx).value().to_owned();
        let State::Ready(catalog) = &self.state else {
            return;
        };
        let offers = catalog.offers.iter();
        let rows = offers
            .filter(|offer| self.version_value(offer) == version)
            .map(|offer| Row::choice(offer.vendor.id(), offer.vendor.title(), &offer.version))
            .collect();
        let chosen = self.vendors.read(cx).value().to_owned();
        self.vendors
            .update(cx, |vendors, cx| vendors.show(rows, &chosen, cx));
        cx.notify();
    }

    /// L'offerta scelta.
    fn offer(&self, cx: &App) -> Option<&Offer> {
        let State::Ready(catalog) = &self.state else {
            return None;
        };
        let (versions, vendors) = (self.versions.read(cx), self.vendors.read(cx));
        catalog.offers.iter().find(|offer| {
            self.version_value(offer) == versions.value() && offer.vendor.id() == vendors.value()
        })
    }

    // --- Scaricare ---

    fn target(&self, cx: &App) -> Result<PathBuf, String> {
        let text = self.place.read(cx).document.text();
        match text.trim() {
            "" => Err("Scrivi la posizione".into()),
            text => absolute_place(text),
        }
    }

    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        let target = self.target(cx);
        let (offer, place) = match (self.offer(cx).cloned(), target) {
            (Some(offer), Ok(place)) => (offer, place),
            (None, _) => {
                if self.problem().is_none() {
                    self.error = Some("Aspetta l'elenco delle versioni".into());
                }
                return cx.notify();
            }
            (_, Err(error)) => {
                self.error = Some(error);
                return cx.notify();
            }
        };
        let (sdks, kind) = (self.sdks.clone(), self.kind);
        let (job, events) = creation::spawn(move |control| {
            control.say("Cerco il file…");
            let release = sdk_catalog::release(control, &sdks.sites, &offer)?;
            sdk_store::install(control, &sdks, kind, offer.vendor, &release, &place)
        });
        let reading = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let updated = this.update(cx, |this, cx| {
                    match event {
                        Progress::Text(text) => this.status = Some(text),
                        Progress::Finished(result) => {
                            this.status = None;
                            if let Some((_, reading)) = this.running.take() {
                                reading.detach();
                            }
                            match result {
                                Ok(sdk) => cx.emit(SdkDialogEvent::Installed(sdk)),
                                Err(error) => {
                                    let package = this.kind.package();
                                    this.error = Some(format!("{package} non scaricato: {error}"));
                                }
                            }
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        self.error = None;
        self.running = Some((job, reading));
        cx.notify();
    }

    /// Ferma il download; se non c'è, chiude la finestra.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        match self.running.take() {
            Some(_) => {
                self.status = None;
                self.error = Some("Download annullato".into());
            }
            None => cx.emit(SdkDialogEvent::Closed),
        }
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            let text = path.display().to_string();
                            this.place.update(cx, |editor, cx| {
                                let document = developme_core::Document::new(&text);
                                editor.set_document(document, window, cx);
                            });
                        }
                    }
                    Ok(Err(error)) => this.error = Some(format!("{error:#}")),
                    Ok(Ok(None)) | Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // --- Tastiera ---

    /// I controlli nell'ordine di Tab. npm sta sempre nella cartella di Fucina.
    fn stops(&self, cx: &App) -> Vec<FocusHandle> {
        let mut stops = vec![self.versions.focus_handle(cx)];
        if self.kind == Kind::Java {
            stops.push(self.vendors.focus_handle(cx));
        }
        if self.kind != Kind::Npm {
            stops.push(self.place.focus_handle(cx));
        }
        stops
    }

    fn move_focus(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stops = self.stops(cx);
        let at = stops.iter().position(|focus| focus.is_focused(window));
        let step = if back { stops.len() - 1 } else { 1 };
        let next = at.map_or(0, |at| (at + step) % stops.len());
        window.focus(&stops[next], cx);
        self.form_scroll.scroll_to_item(next);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.cancel(cx),
            "enter" => self.confirm(cx),
            "tab" => self.move_focus(event.keystroke.modifiers.shift, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    // --- Disegno ---

    fn form(&self, colors: Colors, window: &Window, cx: &mut Context<Self>) -> Vec<Div> {
        let title = |text: &'static str| div().text_color(colors.muted).child(text);
        let row = || div().flex().flex_col().flex_none().gap_1();
        let mut rows = vec![row().child(title("Versione")).child(self.versions.clone())];
        if self.kind == Kind::Java {
            rows.push(
                row()
                    .child(title("Distributore"))
                    .child(self.vendors.clone()),
            );
        }
        if self.kind != Kind::Npm {
            let line_height = cx.global::<Settings>().preferences().editor_line_height();
            let input = field(&self.place, colors, window, cx)
                .debug_selector(|| "sdk-place".into())
                .flex_1()
                .min_w_0()
                .h(line_height + px(6.));
            let browse = button("sdk-browse", "Sfoglia…", colors)
                .flex_none()
                .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx)));
            rows.push(
                row().child(title("Posizione")).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(input)
                        .child(browse),
                ),
            );
        }
        rows
    }

    /// Da dove arriva e dove andrà.
    fn note(&self, cx: &App) -> Option<String> {
        let offer = self.offer(cx)?;
        let vendor = offer.vendor;
        let place = self.target(cx).ok()?;
        let version = match offer.version.as_str() {
            "" => format!("{}…", offer.major),
            version => version.to_owned(),
        };
        let folder = place.join(folder_name(vendor, &version));
        Some(format!(
            "Si scarica da {}, si controlla con l'impronta che pubblica e va in {}",
            vendor.title(),
            folder.display()
        ))
    }

    /// La versione chiesta da un file del progetto, se non è tra quelle offerte.
    fn missing(&self, cx: &App) -> Option<String> {
        let (_, wanted) = split_prefix(self.wanted.as_deref()?);
        let offer = self.offer(cx)?;
        let found = match self.kind {
            Kind::Java => crate::sdk::major(wanted) == Some(offer.major),
            _ => numbers(&offer.version).starts_with(&numbers(wanted)),
        };
        let is_other = !found && !numbers(wanted).is_empty();
        is_other.then(|| format!("Il progetto chiede {wanted}"))
    }
}

impl Focusable for SdkDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.versions.focus_handle(cx)
    }
}

impl Render for SdkDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let running = self.is_running();
        let rows = self.form(colors, window, cx);
        let muted = |text: String| div().text_color(colors.muted).child(text);
        let problems = match &self.state {
            State::Ready(catalog) => catalog.problems.clone(),
            _ => Vec::new(),
        };
        let done = self.status.as_deref().filter(|_| running).and_then(percent);
        let status: Option<SharedString> = match (&self.status, done, &self.state) {
            (_, Some(done), _) => Some(format!("Scarico… {done:.0}%").into()),
            // Prima della percentuale `curl` disegna un'animazione.
            (Some(text), ..) if text.starts_with(['#', '-', '=']) => Some("Scarico…".into()),
            (Some(text), ..) => Some(text.clone().into()),
            (None, _, State::Loading { .. }) => Some("Leggo l'elenco delle versioni…".into()),
            _ if running => Some("Un momento…".into()),
            _ => None,
        };
        let error = self.problem().map(str::to_owned);
        let failed = matches!(self.state, State::Failed(_));
        let bar = running.then(|| {
            div()
                .debug_selector(|| "sdk-progress".into())
                .flex_none()
                .w_full()
                .h(px(4.))
                .rounded(px(2.))
                .bg(colors.hover)
                .child(
                    div()
                        .h_full()
                        .rounded(px(2.))
                        .w(relative(done.unwrap_or(0.) / 100.))
                        .bg(colors.accent),
                )
        });
        let message = match (error, status) {
            (Some(error), _) => div().text_color(colors.error).child(error),
            (None, Some(status)) => div().text_color(colors.muted).child(status),
            (None, None) => div(),
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                popup(colors)
                    .debug_selector(|| "sdk-dialog".into())
                    .flex()
                    .flex_col()
                    .w(px(560.))
                    .max_w(relative(0.94))
                    .max_h(relative(0.94))
                    .overflow_hidden()
                    .on_key_down(cx.listener(Self::key_down))
                    .capture_action(cx.listener(|this, _: &Newline, _, cx| {
                        cx.stop_propagation();
                        this.confirm(cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Indent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(false, window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Outdent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(true, window, cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(colors.outline())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Scarica {}", self.kind.package())),
                    )
                    .child(
                        div()
                            .id("sdk-form")
                            .track_scroll(&self.form_scroll)
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .gap_3()
                            .p_4()
                            .overflow_y_scroll()
                            .children(rows)
                            .children(self.missing(cx).map(|text| muted(text).flex_none()))
                            .children(self.note(cx).map(|text| muted(text).flex_none()))
                            .children(problems.into_iter().map(|text| muted(text).flex_none())),
                    )
                    .children(bar)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(colors.outline())
                            .child(
                                div()
                                    .id("sdk-message")
                                    .flex_1()
                                    .min_w_0()
                                    .max_h(px(80.))
                                    .overflow_y_scroll()
                                    .child(message),
                            )
                            .children(failed.then(|| {
                                button("sdk-retry", "Riprova", colors)
                                    .flex_none()
                                    .debug_selector(|| "sdk-retry".into())
                                    .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
                            }))
                            .child(
                                button("sdk-cancel", "Annulla", colors)
                                    .flex_none()
                                    .debug_selector(|| "sdk-cancel".into())
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                            )
                            .child(
                                primary_button("sdk-download", "Scarica", colors)
                                    .flex_none()
                                    .debug_selector(|| "sdk-download".into())
                                    .when(running || failed, |button| button.opacity(0.5))
                                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_progress_of_curl_is_read() {
        assert_eq!(percent("######      45.3%"), Some(45.3));
        assert_eq!(percent("#### 100,0%"), Some(100.));
        assert_eq!(percent("-#O=-  #"), None);
        assert_eq!(percent(""), None);
    }
}
