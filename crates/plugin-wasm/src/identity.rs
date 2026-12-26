//! Come può presentarsi un plugin esterno. Nome e titoli si vedono anche quando si chiede
//! all'utente se fidarsi: non devono ingannarlo.

use std::collections::BTreeSet;

use developme_plugin_api::Manifest;

pub fn check(manifest: &Manifest) -> Result<(), String> {
    identifier("l'identificatore", &manifest.id)?;
    let extra = " -_.+&'()";
    let known = |c: char| c.is_ascii_alphanumeric() || latin(c).is_some() || extra.contains(c);
    let name = &manifest.name;
    if name.trim() != name || name.is_empty() || name.chars().count() > 40 {
        return Err("il nome deve avere da 1 a 40 caratteri, senza spazi intorno".into());
    }
    if !name.chars().all(known) {
        return Err("il nome può avere solo lettere latine, numeri, spazi e -_.+&'()".into());
    }
    let version = &manifest.version;
    let known = |c: char| c.is_ascii_alphanumeric() || ".-+".contains(c);
    if version.is_empty() || version.len() > 30 || !version.chars().all(known) {
        return Err("la versione non è valida: scrivila come 1.2.0".into());
    }
    if manifest.commands.len() > 100 || manifest.panels.len() > 10 {
        return Err("può avere al massimo 100 comandi e 10 pannelli".into());
    }
    let mut seen = BTreeSet::new();
    for command in &manifest.commands {
        identifier("l'identificatore di un comando", &command.id)?;
        title(&command.title)?;
        if !seen.insert(&command.id) {
            return Err(format!("dichiara due volte il comando {}", command.id));
        }
    }
    let mut seen = BTreeSet::new();
    for panel in &manifest.panels {
        identifier("l'identificatore di un pannello", &panel.id)?;
        title(&panel.title)?;
        if !seen.insert(&panel.id) {
            return Err(format!("dichiara due volte il pannello {}", panel.id));
        }
        // Un'icona è solo una forma: niente riferimenti ad altri file né entità.
        let icon = panel.icon.to_ascii_lowercase();
        if icon.len() > 8192
            || ["href", "url(", "<!", "<?"]
                .iter()
                .any(|bad| icon.contains(bad))
        {
            return Err("l'icona di un pannello deve essere un SVG semplice".into());
        }
    }
    Ok(())
}

/// Un plugin esterno non può farsi passare per uno incluso. `reserved` sono gli
/// identificatori e i nomi già presi.
pub fn check_reserved(manifest: &Manifest, reserved: &[String]) -> Result<(), String> {
    let titles = manifest.panels.iter().map(|panel| &panel.title);
    for text in [&manifest.id, &manifest.name].into_iter().chain(titles) {
        let look = appearance(text);
        if let Some(taken) = reserved.iter().find(|taken| appearance(taken) == look) {
            return Err(format!(
                "«{text}» si confonde con «{taken}», che fa parte di Fucina"
            ));
        }
    }
    Ok(())
}

/// Senza punti, che separano il plugin dai suoi comandi e pannelli.
fn identifier(what: &str, id: &str) -> Result<(), String> {
    let known = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    if id.is_empty() || id.len() > 60 || !id.chars().all(known) {
        return Err(format!(
            "{what} può avere solo lettere minuscole, numeri, - e _: «{}»",
            id.escape_debug()
        ));
    }
    Ok(())
}

fn title(text: &str) -> Result<(), String> {
    // Anche i caratteri invisibili che cambiano la direzione del testo.
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    if text.trim().is_empty() || text.chars().count() > 100 || text.chars().any(hidden) {
        return Err("un titolo è vuoto, troppo lungo o ha caratteri invisibili".into());
    }
    Ok(())
}

/// Due testi con lo stesso risultato si scambiano facilmente a colpo d'occhio.
fn appearance(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| latin(c).unwrap_or(c))
        .filter(char::is_ascii_alphanumeric)
        .map(|c| match c {
            '0' => 'o',
            '1' | 'i' => 'l',
            '3' => 'e',
            '5' => 's',
            c => c,
        })
        .collect()
}

/// La lettera minuscola senza accento, per quelle accentate delle lingue occidentali.
fn latin(c: char) -> Option<char> {
    let c = c.to_lowercase().next()?;
    Some(match c {
        'à'..='æ' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' | 'ø' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        'ß' => 's',
        _ => return None,
    })
}
