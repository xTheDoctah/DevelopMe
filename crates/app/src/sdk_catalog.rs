//! Ciò che si può scaricare: i JDK di più distributori, Node e npm, sempre da fonti ufficiali e
//! con l'impronta pubblicata da loro.

use std::env;

use serde_json::Value;

use crate::{
    creation::Control,
    sdk::{Kind, is_plain, major, numbers, split_prefix},
    sdk_store::{self, Checksum},
};

/// Gli indirizzi delle fonti. Nei test è un servizio su questo computer.
#[derive(Debug, Clone)]
pub struct Sites {
    adoptium: String,
    corretto_index: String,
    corretto: String,
    azul: String,
    node: String,
    npm: String,
}

impl Default for Sites {
    fn default() -> Self {
        Self {
            adoptium: "https://api.adoptium.net".into(),
            corretto_index: "https://corretto.github.io".into(),
            corretto: "https://corretto.aws".into(),
            azul: "https://api.azul.com".into(),
            node: "https://nodejs.org".into(),
            npm: "https://registry.npmjs.org".into(),
        }
    }
}

impl Sites {
    #[cfg(test)]
    pub fn local(address: &str) -> Self {
        let address = || address.to_owned();
        Self {
            adoptium: address(),
            corretto_index: address(),
            corretto: address(),
            azul: address(),
            node: address(),
            npm: address(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    Temurin,
    Corretto,
    Zulu,
    Node,
    Npm,
}

impl Vendor {
    pub fn title(self) -> &'static str {
        match self {
            Self::Temurin => "Eclipse Temurin",
            Self::Corretto => "Amazon Corretto",
            Self::Zulu => "Azul Zulu",
            Self::Node => "nodejs.org",
            Self::Npm => "registry.npmjs.org",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Temurin => "temurin",
            Self::Corretto => "corretto",
            Self::Zulu => "zulu",
            Self::Node => "node",
            Self::Npm => "npm",
        }
    }
}

/// Una versione che si può scaricare.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub vendor: Vendor,
    /// Vuota se si saprà solo chiedendo i dettagli.
    pub version: String,
    pub major: u64,
    pub lts: bool,
    /// Come chiedere i dettagli, o i dettagli stessi.
    details: Details,
}

#[derive(Debug, Clone, PartialEq)]
enum Details {
    Ask,
    Package(String),
    Known(Release),
}

/// Tutto ciò che serve per scaricare e controllare.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub link: String,
    pub checksum: Checksum,
}

/// Le offerte, dalla più recente, e ciò che non si è riusciti a leggere.
#[derive(Debug, Default)]
pub struct Catalog {
    pub offers: Vec<Offer>,
    pub problems: Vec<String>,
}

impl Catalog {
    /// Quella da proporre: la voluta, se c'è, o l'ultima LTS.
    pub fn suggested(&self, kind: Kind, wanted: Option<&str>) -> Option<&Offer> {
        let wanted = wanted.map(|version| split_prefix(version).1);
        let same = |offer: &&Offer| match (kind, wanted) {
            (_, None) => false,
            (Kind::Java, Some(wanted)) => major(wanted) == Some(offer.major),
            (_, Some(wanted)) => {
                let wanted = numbers(wanted);
                !wanted.is_empty() && numbers(&offer.version).starts_with(&wanted)
            }
        };
        (self.offers.iter().find(same))
            .or_else(|| self.offers.iter().find(|offer| offer.lts))
            .or(self.offers.first())
    }
}

/// Chiede a un distributore le sue versioni.
type Source = fn(&Control, &Sites) -> Result<Vec<Offer>, String>;

/// Le versioni con anni di aggiornamenti: la 8, la 11, la 17 e poi una ogni due anni.
fn is_java_lts(major: u64) -> bool {
    [8, 11].contains(&major) || (major >= 17 && (major - 17).is_multiple_of(4))
}

/// Le LTS e la più recente, per ogni distributore.
fn worth_showing(mut offers: Vec<Offer>) -> Vec<Offer> {
    let newest = offers.iter().map(|offer| offer.major).max();
    offers.retain(|offer| offer.lts || Some(offer.major) == newest);
    offers
}

/// Va chiamata in background.
pub fn catalog(control: &Control, sites: &Sites, kind: Kind) -> Result<Catalog, String> {
    let mut catalog = Catalog::default();
    match kind {
        Kind::Node => {
            let answer = json(control, &format!("{}/dist/index.json", sites.node))?;
            catalog.offers = node_offers(&answer);
        }
        Kind::Npm => {
            let answer = json(control, &format!("{}/-/package/npm/dist-tags", sites.npm))?;
            catalog.offers = npm_offers(&answer);
        }
        Kind::Java => {
            let sources: [(Vendor, Source); 3] = [
                (Vendor::Temurin, temurin),
                (Vendor::Corretto, corretto),
                (Vendor::Zulu, zulu),
            ];
            for (vendor, ask) in sources {
                control.check()?;
                control.say(format!("Leggo le versioni di {}…", vendor.title()));
                match ask(control, sites) {
                    Ok(offers) => catalog.offers.extend(worth_showing(offers)),
                    Err(error) => catalog
                        .problems
                        .push(format!("{}: {error}", vendor.title())),
                }
            }
            catalog
                .offers
                .sort_by_key(|offer| std::cmp::Reverse(offer.major));
        }
    }
    control.check()?;
    match (catalog.offers.is_empty(), catalog.problems.is_empty()) {
        (true, true) => Err("nessuna versione per questo sistema".into()),
        (true, false) => Err(catalog.problems.join(". ")),
        (false, _) => Ok(catalog),
    }
}

/// I dettagli di un'offerta. Va chiamata in background.
pub fn release(control: &Control, sites: &Sites, offer: &Offer) -> Result<Release, String> {
    let found = match (&offer.details, offer.vendor) {
        (Details::Known(release), _) => Some(release.clone()),
        (_, Vendor::Temurin) => {
            let (system, processor) = (adoptium_system(), adoptium_processor());
            let answer = json(
                control,
                &format!(
                    "{}/v3/assets/latest/{}/hotspot?os={system}&architecture={processor}\
                     &image_type=jdk&vendor=eclipse",
                    sites.adoptium, offer.major
                ),
            )?;
            temurin_release(&answer)
        }
        (Details::Package(id), _) => {
            let link = format!("{}/metadata/v1/zulu/packages/{id}", sites.azul);
            zulu_release(&json(control, &link)?, &offer.version)
        }
        (_, Vendor::Node) => {
            let folder = format!("{}/dist/v{}", sites.node, offer.version);
            let sums = sdk_store::get(control, &format!("{folder}/SHASUMS256.txt"))?;
            let name = format!("node-v{}-{}", offer.version, node_file());
            checksum_of(&String::from_utf8_lossy(&sums), &name).map(|checksum| Release {
                version: offer.version.clone(),
                link: format!("{folder}/{name}"),
                checksum: Checksum::Sha256(checksum),
            })
        }
        (_, Vendor::Npm) => {
            let answer = json(control, &format!("{}/npm/{}", sites.npm, offer.version))?;
            npm_release(&answer, &offer.version)
        }
        _ => None,
    };
    let found = found.filter(is_sound);
    found.ok_or_else(|| {
        format!(
            "{} non dà un archivio con la sua impronta per questo sistema",
            offer.vendor.title()
        )
    })
}

/// La versione finisce nel nome di una cartella, e il resto in una richiesta.
fn is_sound(release: &Release) -> bool {
    let secure = release.link.starts_with("https://")
        || cfg!(test) && release.link.starts_with("http://127.0.0.1:");
    is_version(&release.version) && secure && release.checksum.is_complete()
}

fn is_version(version: &str) -> bool {
    is_plain(version) && !version.contains(['/', '*']) && !numbers(version).is_empty()
}

fn json(control: &Control, link: &str) -> Result<Value, String> {
    let answer = sdk_store::get(control, link)?;
    serde_json::from_slice(&answer).map_err(|_| {
        let name = link.split('/').nth(2).unwrap_or(link);
        format!("la risposta di {name} non è quella attesa")
    })
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

// --- Java ---

const ARCHIVE: &str = if cfg!(windows) { "zip" } else { "tar.gz" };

fn adoptium_system() -> &'static str {
    match env::consts::OS {
        "macos" => "mac",
        "linux" if cfg!(target_env = "musl") => "alpine-linux",
        other => other,
    }
}

fn adoptium_processor() -> &'static str {
    match env::consts::ARCH {
        "x86_64" => "x64",
        other => other,
    }
}

fn temurin(control: &Control, sites: &Sites) -> Result<Vec<Offer>, String> {
    let link = format!("{}/v3/info/available_releases", sites.adoptium);
    let answer = json(control, &link)?;
    let majors = answer["available_releases"].as_array();
    let majors = majors.into_iter().flatten().filter_map(Value::as_u64);
    // Quella in sviluppo compare prima di essere pronta.
    let newest = answer["most_recent_feature_release"].as_u64();
    let ready = majors.filter(|major| newest.is_none_or(|newest| *major <= newest));
    Ok(ready
        .map(|major| Offer {
            vendor: Vendor::Temurin,
            version: String::new(),
            major,
            lts: is_java_lts(major),
            details: Details::Ask,
        })
        .collect())
}

fn temurin_release(answer: &Value) -> Option<Release> {
    let release = answer.get(0)?;
    let package = &release["binary"]["package"];
    let version = text(&release["version"]["openjdk_version"])?;
    Some(Release {
        version: version.split('+').next()?.to_owned(),
        link: text(&package["link"])?,
        checksum: Checksum::Sha256(text(&package["checksum"])?),
    })
}

fn corretto(control: &Control, sites: &Sites) -> Result<Vec<Offer>, String> {
    let link = format!(
        "{}/corretto-downloads/latest_links/indexmap_with_checksum.json",
        sites.corretto_index
    );
    let answer = json(control, &link)?;
    let system = match env::consts::OS {
        "linux" if cfg!(target_env = "musl") => "alpine",
        other => other,
    };
    Ok(corretto_offers(
        &answer[system][adoptium_processor()]["jdk"],
        &sites.corretto,
    ))
}

fn corretto_offers(answer: &Value, site: &str) -> Vec<Offer> {
    let versions = answer.as_object().into_iter().flatten();
    versions
        .filter_map(|(major, files)| {
            let major = major.parse().ok()?;
            let file = &files[ARCHIVE];
            let path = text(&file["resource"])?;
            // `/downloads/resources/21.0.2.13.1/amazon-corretto-…`
            let version = path.split('/').rev().nth(1)?.to_owned();
            Some(Offer {
                vendor: Vendor::Corretto,
                version: version.clone(),
                major,
                lts: is_java_lts(major),
                details: Details::Known(Release {
                    version,
                    link: format!("{site}{path}"),
                    checksum: Checksum::Sha256(text(&file["checksum_sha256"])?),
                }),
            })
        })
        .collect()
}

fn zulu(control: &Control, sites: &Sites) -> Result<Vec<Offer>, String> {
    let link = format!(
        "{}/metadata/v1/zulu/packages/?os={}&arch={}&archive_type={ARCHIVE}\
         &java_package_type=jdk&javafx_bundled=false&crac_supported=false&latest=true\
         &release_status=ga&availability_types=CA&page_size=200",
        sites.azul,
        env::consts::OS,
        adoptium_processor()
    );
    Ok(zulu_offers(&json(control, &link)?))
}

fn zulu_offers(answer: &Value) -> Vec<Offer> {
    let mut found: Vec<Offer> = Vec::new();
    for package in answer.as_array().into_iter().flatten() {
        let offer = || {
            let name = package["name"].as_str()?;
            if name.contains("musl") != cfg!(target_env = "musl") {
                return None;
            }
            let version = package["java_version"].as_array()?.iter();
            let version: Vec<_> = version.map(Value::as_u64).collect::<Option<_>>()?;
            let id = package["package_uuid"].as_str()?;
            let written: Vec<_> = version.iter().map(u64::to_string).collect();
            let major = *version.first()?;
            is_plain(id).then(|| Offer {
                vendor: Vendor::Zulu,
                version: written.join("."),
                major,
                lts: is_java_lts(major),
                details: Details::Package(id.to_owned()),
            })
        };
        let Some(offer) = offer() else { continue };
        match found.iter_mut().find(|known| known.major == offer.major) {
            Some(known) if numbers(&known.version) < numbers(&offer.version) => *known = offer,
            Some(_) => {}
            None => found.push(offer),
        }
    }
    found
}

fn zulu_release(answer: &Value, version: &str) -> Option<Release> {
    Some(Release {
        version: version.to_owned(),
        link: text(&answer["download_url"])?,
        checksum: Checksum::Sha256(text(&answer["sha256_hash"])?),
    })
}

// --- Node e npm ---

fn node_processor() -> &'static str {
    match env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    }
}

/// La fine del nome dell'archivio per questo sistema.
pub fn node_file() -> String {
    let processor = node_processor();
    match env::consts::OS {
        "windows" => format!("win-{processor}.zip"),
        "macos" => format!("darwin-{processor}.tar.gz"),
        system if cfg!(target_env = "musl") => format!("{system}-{processor}-musl.tar.gz"),
        system => format!("{system}-{processor}.tar.gz"),
    }
}

/// Lo stesso archivio, come lo chiama l'elenco delle versioni.
pub fn node_label() -> String {
    let processor = node_processor();
    match env::consts::OS {
        "windows" => format!("win-{processor}-zip"),
        "macos" => format!("osx-{processor}-tar"),
        system if cfg!(target_env = "musl") => format!("{system}-{processor}-musl"),
        system => format!("{system}-{processor}"),
    }
}

fn node_offers(answer: &Value) -> Vec<Offer> {
    let label = node_label();
    let mut found = Vec::new();
    for release in answer.as_array().into_iter().flatten() {
        let version = release["version"].as_str().unwrap_or_default();
        let version = version.trim_start_matches('v');
        let files = release["files"].as_array().into_iter().flatten();
        // Le versioni di prova hanno un trattino.
        let usable = is_version(version)
            && !version.contains('-')
            && files.into_iter().any(|file| *file == *label);
        if let Some(major) = major(version).filter(|_| usable) {
            found.push(Offer {
                vendor: Vendor::Node,
                version: version.to_owned(),
                major,
                lts: release["lts"].is_string(),
                details: Details::Ask,
            });
        }
    }
    found.sort_by_key(|offer| std::cmp::Reverse(numbers(&offer.version)));
    found
}

/// L'impronta di un file in un elenco come `SHASUMS256.txt`.
fn checksum_of(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (checksum, file) = line.split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| checksum.to_owned())
    })
}

/// L'ultima di ogni generazione ancora utile. Quelle più vecchie non funzionano con Node di oggi.
fn npm_offers(answer: &Value) -> Vec<Offer> {
    const OLDEST: u64 = 8;
    let mut found: Vec<Offer> = Vec::new();
    for (tag, version) in answer.as_object().into_iter().flatten() {
        let version = version.as_str().unwrap_or_default();
        let official = tag == "latest" || tag.starts_with("latest-") || tag.starts_with("next-");
        let stable = is_version(version) && !version.contains('-');
        let Some(major) = major(version).filter(|major| *major >= OLDEST && official && stable)
        else {
            continue;
        };
        let offer = Offer {
            vendor: Vendor::Npm,
            version: version.to_owned(),
            major,
            lts: false,
            details: Details::Ask,
        };
        match found.iter_mut().find(|known| known.major == major) {
            Some(known) if numbers(&known.version) < numbers(version) => *known = offer,
            Some(_) => {}
            None => found.push(offer),
        }
    }
    found.sort_by_key(|offer| std::cmp::Reverse(offer.major));
    found
}

fn npm_release(answer: &Value, version: &str) -> Option<Release> {
    let package = &answer["dist"];
    let integrity = package["integrity"].as_str()?;
    let same = answer["version"].as_str() == Some(version);
    same.then_some(Release {
        version: version.to_owned(),
        link: text(&package["tarball"])?,
        checksum: Checksum::Sha512(integrity.strip_prefix("sha512-")?.to_owned()),
    })
}

/// Il nome della cartella di una versione.
pub fn folder_name(vendor: Vendor, version: &str) -> String {
    match vendor {
        Vendor::Node => format!("v{version}"),
        Vendor::Npm => version.to_owned(),
        jdk => format!("{}-{version}", jdk.id()),
    }
}
