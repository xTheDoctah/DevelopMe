//! L'aspetto della finestra per creare un progetto.

use std::ops::Range;

use gpui::{
    AnyElement, Context, Div, FontWeight, SharedString, Stateful, Window, div, prelude::*, px,
    relative, transparent_black, uniform_list,
};

use crate::{
    commands::{Indent, Move, Newline, Outdent},
    generators::command_line,
    icons::{self, icon},
    initializr::{BOOT, Dependency, JAVA},
    java_template::{Build, DEFAULT_RELEASE},
    new_project::{
        ADVANCED, ARTIFACT, BUILD, DSL, GIT, GROUP, Generator, INSTALL, Item, JDK, NAME, NODE,
        NewProject, PACKAGE, PLACE, REPLACE, Row, SEARCH, SOURCE, Service, TITLE,
    },
    sdk::major,
    settings::Settings,
    theme::{self, Colors},
    widgets::{button, checkbox, field, popup, primary_button, radio},
};

/// Sotto questa larghezza della finestra dell'editor, l'elenco delle categorie si restringe.
const NARROW: f32 = 640.;

fn label(item: Item) -> &'static str {
    match item {
        Item::Field(NAME) => "Nome",
        Item::Field(PLACE) => "Posizione",
        Item::Field(GROUP) => "Gruppo",
        Item::Field(ARTIFACT) => "Artefatto",
        Item::Field(PACKAGE) => "Package",
        Item::Field(SEARCH) => "Dipendenze: cerca, scegli con le frecce, Invio aggiunge o toglie",
        Item::Field(SOURCE) => "Cartella da salvare",
        Item::Field(TITLE) => "Nome del modello",
        Item::Field(REPLACE) => "Nome da sostituire con quello di ogni nuovo progetto",
        Item::Field(_) => "",
        Item::Choice("type") => "Tipo di progetto",
        Item::Choice("language") => "Linguaggio",
        Item::Choice("bootVersion") => "Spring Boot",
        Item::Choice("packaging") => "Pacchetto",
        Item::Choice("configurationFileFormat") => "File di configurazione",
        Item::Choice("style") => "Fogli di stile",
        Item::Choice(BUILD) => "Sistema di build",
        Item::Choice(DSL) => "DSL di Gradle",
        Item::Choice("python-tool") => "Ambiente e strumento",
        Item::Choice("javascript-with" | "typescript-with") => "Tipo di progetto",
        Item::Choice("crate") => "Tipo di progetto",
        Item::Choice("angular-with") => "Da cosa partire",
        Item::Choice("react-script" | "vue-script" | "svelte-script") => "Linguaggio",
        Item::Choice(id) => id,
        Item::Menu(NODE) => "Node",
        Item::Menu(JAVA) => "Java",
        Item::Menu(_) => "JDK",
        Item::Switch("routing") => "Routing",
        Item::Switch("ssr") => "Rendering sul server (SSR)",
        Item::Switch("tests") => "File per i test",
        Item::Switch("sample") => "Aggiungi codice di esempio",
        Item::Switch("eslint") => "ESLint invece di Oxlint",
        Item::Switch(ADVANCED) => "Impostazioni avanzate",
        Item::Switch(INSTALL) => "Installa subito le dipendenze, nel pannello Esecuzione",
        Item::Switch(GIT) => "Crea un repository git",
        Item::Switch(id) => id,
    }
}

/// Le scelte che possono essere tante: restano un elenco compatto.
const LISTS: [&str; 1] = [BOOT];

fn muted(text: impl Into<SharedString>, colors: Colors) -> Div {
    div().text_color(colors.muted).child(text.into())
}

impl NewProject {
    /// L'elenco delle categorie, con un titolo per ogni gruppo.
    fn sidebar(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let colors = theme::colors(cx);
        let mut last = "";
        let rows: Vec<_> = (self.generators.iter().enumerate())
            .map(|(index, generator)| {
                let title = generator.group();
                let header = (title != last).then_some(title);
                last = title;
                let selector = format!("template-{}", generator.id());
                let (source, tint) = icons::generator_icon(generator, colors);
                // Titolo e voce insieme: così la posizione è quella della categoria.
                div()
                    .flex_none()
                    .children(header.map(|title| {
                        muted(title, colors)
                            .px_3()
                            .pt(px(if index == 0 { 0. } else { 8. }))
                            .pb(px(2.))
                            .text_size(px(11.))
                    }))
                    .child(
                        div()
                            .id(("generator", index))
                            .debug_selector(|| selector)
                            .px_3()
                            .py(px(5.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .map(|row| match index == self.generator {
                                true => row.bg(colors.selection),
                                false => row.hover(move |row| row.bg(colors.hover)),
                            })
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.choose_generator(index, cx)),
                            )
                            .child(icon(source, 16., tint))
                            .child(div().min_w_0().truncate().child(generator.title())),
                    )
            })
            .collect();
        let focused = self.list.is_focused(window);
        div()
            .id("templates")
            .track_focus(&self.list)
            .track_scroll(&self.list_scroll)
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .p_2()
            .border_1()
            .border_color(match focused {
                true => colors.accent,
                false => transparent_black().into(),
            })
            .overflow_y_scroll()
            .children(rows)
    }

    fn row(&mut self, item: Item, window: &Window, cx: &mut Context<Self>) -> Div {
        let colors = theme::colors(cx);
        let title = || muted(label(item), colors);
        match item {
            Item::Field(index) => {
                let line_height = cx.global::<Settings>().preferences().editor_line_height();
                let input = field(&self.fields[index], colors, window, cx)
                    .debug_selector(|| format!("project-field-{index}"))
                    .flex_1()
                    .min_w_0()
                    .h(line_height + px(6.));
                let browse = [PLACE, SOURCE].contains(&index).then(|| {
                    button(("browse", index), "Sfoglia…", colors)
                        .flex_none()
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.browse(index, window, cx)),
                        )
                });
                let chosen = (index == SEARCH).then(|| self.chosen_dependencies(cx));
                let found = (index == SEARCH).then(|| self.found_dependencies(cx));
                column()
                    .child(title())
                    .children(chosen.flatten())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(input)
                            .children(browse),
                    )
                    .children(found)
            }
            Item::Choice(id) => {
                let choice = &self.choices[id];
                let is_list = LISTS.contains(&id);
                let buttons = choice.values.iter().enumerate();
                let buttons = buttons.map(|(index, (value, name))| {
                    let selector = format!("choice-{id}-{value}");
                    let selected = index == choice.selected;
                    let one = match (is_list, selected) {
                        (false, _) => radio((id, index), name.clone(), selected, colors),
                        (true, true) => {
                            button((id, index), format!("✓ {name}"), colors).bg(colors.selection)
                        }
                        (true, false) => button((id, index), name.clone(), colors),
                    };
                    one.debug_selector(|| selector)
                        .on_click(cx.listener(move |this, _, _, cx| this.select(id, index, cx)))
                });
                let buttons: Vec<_> = buttons.collect();
                column().child(title()).child(
                    outlined(choice.focus.is_focused(window), colors)
                        .debug_selector(|| format!("choice-{id}"))
                        .track_focus(&choice.focus)
                        .flex()
                        .flex_wrap()
                        .map(|group| match is_list {
                            true => group.gap_1(),
                            false => group.gap_x_4(),
                        })
                        .children(buttons),
                )
            }
            Item::Menu(id) => column().child(title()).child(self.menus[id].clone()),
            Item::Switch(id) => {
                let switch = &self.switches[id];
                column().child(
                    outlined(switch.focus.is_focused(window), colors)
                        .id(id)
                        .debug_selector(|| format!("project-{id}"))
                        .track_focus(&switch.focus)
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(id, cx)))
                        .child(match (id, switch.on) {
                            (ADVANCED, true) => div().w(px(16.)).child("▾").into_any_element(),
                            (ADVANCED, false) => div().w(px(16.)).child("▸").into_any_element(),
                            (_, on) => checkbox("box", on, colors).into_any_element(),
                        })
                        .child(div().min_w_0().child(label(item))),
                )
            }
        }
    }

    /// Le dipendenze già scelte: un clic le toglie.
    fn chosen_dependencies(&self, cx: &mut Context<Self>) -> Option<Div> {
        let colors = theme::colors(cx);
        let boot = self.value(BOOT);
        let all = self.dependencies();
        let chosen = self.chosen.iter().enumerate().filter_map(|(index, id)| {
            let one = all.iter().find(|one| one.id == *id)?;
            let id = id.clone();
            let selector = format!("chosen-{id}");
            Some(
                button(("chosen", index), format!("{}  ×", one.name), colors)
                    .debug_selector(|| selector)
                    .when(!one.is_compatible(boot), |button| {
                        button.text_color(colors.error)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_dependency(&id, cx))),
            )
        });
        let chosen: Vec<_> = chosen.collect();
        (!chosen.is_empty()).then(|| div().flex().flex_wrap().gap_1().children(chosen))
    }

    fn found_dependencies(&self, cx: &mut Context<Self>) -> Div {
        let colors = theme::colors(cx);
        let count = self.rows(cx).len();
        let content = match count {
            0 => muted("Nessuna dipendenza trovata", colors)
                .p_2()
                .into_any_element(),
            _ => uniform_list("dependencies", count, cx.processor(Self::dependency_rows))
                .track_scroll(&self.rows_scroll)
                .size_full()
                .into_any_element(),
        };
        div()
            .debug_selector(|| "dependencies".into())
            .flex_none()
            .h(px(220.))
            .p_1()
            .rounded(px(4.))
            .border_1()
            .border_color(colors.outline())
            .overflow_hidden()
            .child(content)
    }

    fn dependency_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let colors = theme::colors(cx);
        let rows = self.rows(cx);
        let shown = range.filter_map(|row| Some((row, rows.get(row)?)));
        shown
            .map(|(row, content)| match content {
                Row::Header(title) => div()
                    .flex()
                    .items_end()
                    .h(px(26.))
                    .px_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone())
                    .into_any_element(),
                Row::Dependency(index) => {
                    let one = self.dependencies()[*index].clone();
                    self.dependency(row, one, colors, cx).into_any_element()
                }
            })
            .collect()
    }

    fn dependency(
        &self,
        row: usize,
        one: Dependency,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Dependency {
            id,
            name,
            description,
            range,
            ..
        } = one;
        let selector = format!("dependency-{id}");
        let boot = self.value(BOOT);
        let refused = range.filter(|range| !range.contains(boot));
        let detail = match &refused {
            Some(range) => format!("Spring Boot {}", range.describe()),
            None => description.replace('\n', " "),
        };
        let on = self.chosen.contains(&id);
        // Una che non va bene si può solo togliere.
        let usable = refused.is_none() || on;
        div()
            .id(("dependency", row))
            .debug_selector(|| selector)
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .h(px(26.))
            .px_2()
            .rounded(px(4.))
            .map(|line| match self.highlighted == Some(row) {
                true => line.bg(colors.selection),
                false => line.hover(move |line| line.bg(colors.hover)),
            })
            .when(!usable, |line| line.opacity(0.5))
            .when(usable, |line| {
                line.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_dependency(&id, cx)))
            })
            .child(checkbox("box", on, colors))
            .child(div().flex_none().child(name))
            .child(
                muted(detail, colors)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.)),
            )
    }

    /// Avvisa se la versione di Java scelta non c'è ancora.
    fn missing_jdk(&self, java: &str) -> Option<String> {
        let java = major(java)?;
        (!self.jdks.contains(&java)).then(|| {
            format!(
                "Java {java} non è tra i JDK installati: se serve proprio quello, al primo avvio \
                 Fucina propone di scaricarlo"
            )
        })
    }

    /// Ciò che si dice della categoria scelta, sotto i suoi controlli.
    fn notes(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let colors = theme::colors(cx);
        let mut notes = Vec::new();
        match self.current() {
            Generator::Spring => match &self.service {
                Service::Unknown => {}
                Service::Loading { .. } => {
                    notes.push(muted("Leggo le versioni da start.spring.io…", colors))
                }
                Service::Failed(error) => notes.push(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .child(div().text_color(colors.error).child(error.clone()))
                        .child(
                            button("service-retry", "Riprova", colors)
                                .debug_selector(|| "service-retry".into())
                                .on_click(cx.listener(|this, _, _, cx| this.load_service(cx))),
                        ),
                ),
                Service::Ready(_) => {
                    let missing = self.missing_jdk(self.value(JAVA));
                    let missing = missing.filter(|_| !self.jdks.is_empty());
                    notes.extend(missing.map(|text| muted(text, colors)));
                    notes.push(muted(
                        "Il progetto lo crea start.spring.io, che riceve i valori scelti qui, \
                         tranne la posizione",
                        colors,
                    ));
                }
            },
            Generator::Java => {
                let detail = match self.build() {
                    Build::None => "Serve Java. Con più classi, Java 22 o successivo".to_owned(),
                    Build::Maven => {
                        let release = major(self.value(JDK)).unwrap_or(DEFAULT_RELEASE);
                        format!("Servono Java {release} e Maven")
                    }
                    Build::Gradle { .. } => "Servono Java e Gradle".to_owned(),
                };
                notes.push(muted(detail, colors));
            }
            Generator::User(template) => {
                let text = match template.replace.as_str() {
                    "" => "I file del modello si copiano come sono".to_owned(),
                    name => format!(
                        "Dove i file del modello dicono «{name}» ci sarà il nome del progetto, in \
                         minuscolo e con i trattini"
                    ),
                };
                notes.push(muted(text, colors));
                notes.push(
                    div().flex().child(
                        button("template-remove", "Elimina il modello…", colors)
                            .debug_selector(|| "template-remove".into())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask_removal(window, cx)
                            })),
                    ),
                );
            }
            Generator::SaveTemplate => notes.push(muted(
                "I file si copiano nella cartella delle impostazioni, senza quelli ignorati da git, \
                 i collegamenti e le dipendenze installate. Controlla che non ci siano password. Il \
                 nome si sostituisce solo dove è una parola intera; vuoto non si sostituisce nulla",
                colors,
            )),
            _ => {}
        }
        notes.extend((self.template()).map(|template| muted(template.detail, colors)));
        if let Some(arguments) = self.npx(cx) {
            notes.push(muted(
                "Serve Node. Il programma ufficiale si scarica nella versione attuale; verrà \
                 eseguito:",
                colors,
            ));
            notes.push(
                div()
                    .debug_selector(|| "project-command".into())
                    .child(command_line(&arguments)),
            );
        }
        if *self.current() != Generator::SaveTemplate
            && let Ok(root) = self.root(cx)
        {
            let text = format!("Verrà creato in {}", root.display());
            notes.push(muted(text, colors));
        }
        notes
    }
}

fn column() -> Div {
    div().flex().flex_col().flex_none().gap_1()
}

/// Un riquadro che si vede solo quando ha il cursore.
fn outlined(focused: bool, colors: Colors) -> Div {
    div()
        .p(px(2.))
        .rounded(px(5.))
        .border_1()
        .border_color(match focused {
            true => colors.accent,
            false => transparent_black().into(),
        })
}

impl Render for NewProject {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let narrow = window.viewport_size().width < px(NARROW);
        let sidebar = self.sidebar(if narrow { 130. } else { 200. }, window, cx);
        self.keep_focus(window, cx);
        let items = self.items();
        let rows: Vec<_> = (items.into_iter())
            .map(|item| self.row(item, window, cx))
            .collect();
        let form = div()
            .id("project-form")
            .track_scroll(&self.form_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_3()
            .p_4()
            .overflow_y_scroll()
            .children(rows)
            .children(self.notes(cx).into_iter().map(|note| note.flex_none()));
        let creating = self.is_creating();
        let saving = *self.current() == Generator::SaveTemplate;
        let message = match (&self.error, &self.status) {
            (Some(error), _) => div().text_color(colors.error).child(error.clone()),
            (None, Some(status)) => muted(status.clone(), colors),
            (None, None) if creating => muted("Un momento…", colors),
            (None, None) => div(),
        };
        let footer = div()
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
                    .id("project-message")
                    .debug_selector(|| "project-message".into())
                    .flex_1()
                    .min_w_0()
                    .max_h(px(96.))
                    .overflow_y_scroll()
                    .child(message),
            )
            .child(
                button(
                    "project-cancel",
                    if creating { "Annulla" } else { "Chiudi" },
                    colors,
                )
                .flex_none()
                .debug_selector(|| "project-cancel".into())
                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            )
            .child(
                primary_button(
                    "project-create",
                    if saving { "Salva modello" } else { "Crea" },
                    colors,
                )
                .flex_none()
                .debug_selector(|| "project-create".into())
                .when(creating, |button| button.opacity(0.5))
                .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
            );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                popup(colors)
                    .debug_selector(|| "new-project".into())
                    .flex()
                    .flex_col()
                    .w(px(860.))
                    .max_w(relative(0.94))
                    .h(px(640.))
                    .max_h(relative(0.94))
                    .overflow_hidden()
                    .on_key_down(cx.listener(Self::key_down))
                    .capture_action(cx.listener(|this, _: &Newline, window, cx| {
                        cx.stop_propagation();
                        this.enter(window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Indent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(false, window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Outdent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(true, window, cx);
                    }))
                    .capture_action(cx.listener(|this, action: &Move, window, cx| {
                        if !action.extend && this.arrow(action.movement, window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        div()
                            .flex_none()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(colors.outline())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Nuovo progetto"),
                    )
                    .child(
                        div().flex().flex_1().min_h_0().child(sidebar).child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .border_l_1()
                                .border_color(colors.outline())
                                .child(form),
                        ),
                    )
                    .child(footer),
            )
    }
}
