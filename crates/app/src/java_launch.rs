//! Come si avvia un programma Java con il debugger: il JDK, la compilazione, il classpath e le
//! cartelle dei sorgenti.
//!
//! Un file singolo si compila con `javac -g` in una cartella temporanea, invece di lasciarlo
//! compilare a `java File.java`: così le eccezioni che nessuno gestisce si fermano dove
//! nascono, mentre in quel modo le raccoglie il JDK e si vedono solo quando lo stack non c'è
//! più. Con Maven e Gradle sono loro a compilare e a dire il classpath.

use std::{
    collections::VecDeque,
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use developme_plugin_api::Process;
use serde::{Deserialize, Serialize};

use crate::{
    clone_project::find_program,
    detect,
    process::{self, Limited},
    sdk,
};

const GRADLE_FILES: [&str; 2] = ["build.gradle", "build.gradle.kts"];
/// Dove Maven e Gradle mettono i sorgenti, e dove li mette chi non li usa.
const SOURCE_FOLDERS: [&str; 5] = [
    "src/main/java",
    "src/test/java",
    "src",
    "target/generated-sources/annotations",
    "build/generated/sources/annotationProcessor/java/main",
];
/// Quante cartelle visitare in cerca dei moduli, e fino a che profondità.
const MOST_FOLDERS: usize = 500;
const DEEPEST: usize = 4;
/// Il file in cui Maven e Gradle scrivono il classpath, nella cartella temporanea.
const CLASSPATH_FILE: &str = "classpath.txt";
const GRADLE_SCRIPT: &str = "fucina.gradle";
/// Il file con il classpath per `java`, quando non sta nella riga di comando.
const ARGUMENTS_FILE: &str = "argomenti.txt";
/// Oltre, il sistema potrebbe rifiutare il comando: Windows accetta 32767 caratteri in tutto,
/// Linux 128 KB per argomento.
const LONGEST_COMMAND: usize = if cfg!(windows) { 32_000 } else { 120_000 };
/// Da qui `java` legge gli argomenti anche da un file.
const FIRST_WITH_FILES: u64 = 9;
/// Quanto può metterci Java a dire la sua versione.
const PATIENCE: Duration = Duration::from_secs(20);

/// Gli argomenti della richiesta `launch` dell'adapter interno.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Launch {
    pub java: PathBuf,
    /// La classe principale, per esempio `it.prova.Main`.
    pub class: String,
    pub arguments: Vec<String>,
    pub directory: PathBuf,
    pub environment: Vec<(String, String)>,
    /// Si aggiunge a ciò che risulta dalla compilazione.
    pub classpath: Vec<PathBuf>,
    /// Dove cercare i sorgenti.
    pub sources: Vec<PathBuf>,
    /// Assente se il programma è già compilato.
    pub build: Option<Build>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Build {
    Javac {
        compiler: PathBuf,
        file: PathBuf,
        /// Dove cercare le altre classi del programma.
        sources: PathBuf,
    },
    Maven {
        program: PathBuf,
        /// Dove eseguirlo: la radice, se il progetto ha più moduli.
        root: PathBuf,
        module: PathBuf,
    },
    Gradle {
        program: PathBuf,
        module: PathBuf,
    },
}

impl Launch {
    /// Il comando che compila. `temporary` è una cartella vuota.
    pub fn build(&self, temporary: &Path) -> io::Result<Option<Process>> {
        let text = |path: &Path| path.display().to_string();
        let mut environment = self.environment.clone();
        let (program, arguments, directory) = match &self.build {
            None => return Ok(None),
            Some(Build::Javac {
                compiler,
                file,
                sources,
            }) => {
                let mut arguments: Vec<String> =
                    ["-g", "-encoding", "UTF-8", "-d"].map(str::to_owned).into();
                arguments.push(text(temporary));
                arguments.extend(["-sourcepath".to_owned(), text(sources)]);
                if !self.classpath.is_empty() {
                    arguments.extend(["-classpath".to_owned(), join(&self.classpath)?]);
                }
                arguments.push(text(file));
                (compiler, arguments, &self.directory)
            }
            Some(Build::Maven {
                program,
                root,
                module,
            }) => {
                let mut arguments: Vec<String> = ["-q", "-B"].map(str::to_owned).into();
                if let Ok(relative) = module.strip_prefix(root)
                    && !relative.as_os_str().is_empty()
                {
                    // Con i moduli da cui dipende. È l'ultimo: il file resta il suo.
                    let relative = text(relative).replace('\\', "/");
                    arguments.extend(["-pl".to_owned(), relative, "-am".into()]);
                }
                arguments.extend([
                    "compile".to_owned(),
                    "dependency:build-classpath".into(),
                    "-Dmdep.includeScope=runtime".into(),
                    format!(
                        "-Dmdep.outputFile={}",
                        text(&temporary.join(CLASSPATH_FILE))
                    ),
                ]);
                (program, arguments, root)
            }
            Some(Build::Gradle { program, module }) => {
                let script = temporary.join(GRADLE_SCRIPT);
                fs::write(&script, INIT_SCRIPT)?;
                environment.extend([
                    ("FUCINA_MODULE".to_owned(), text(module)),
                    (
                        "FUCINA_CLASSPATH".into(),
                        text(&temporary.join(CLASSPATH_FILE)),
                    ),
                ]);
                let arguments = vec![
                    "-q".to_owned(),
                    "--console=plain".into(),
                    // Lo script legge l'ambiente, che la cache confonderebbe con il progetto.
                    "-Dorg.gradle.configuration-cache=false".into(),
                    "--init-script".into(),
                    text(&script),
                    "fucinaClasspath".into(),
                ];
                (program, arguments, module)
            }
        };
        Ok(Some(Process {
            program: text(program),
            arguments,
            directory: directory.clone(),
            environment,
            ..Process::default()
        }))
    }

    /// Il programma, che si collega al debugger su `port` e aspetta. Va chiamata dopo la
    /// compilazione.
    pub fn command(&self, temporary: &Path, port: u16) -> Result<Process, String> {
        self.command_within(LONGEST_COMMAND, temporary, port)
    }

    /// Se il comando è più lungo di `longest`, il classpath va in un file di `temporary`, che
    /// deve restare finché il programma non è partito.
    fn command_within(
        &self,
        longest: usize,
        temporary: &Path,
        port: u16,
    ) -> Result<Process, String> {
        let mut classpath = Vec::new();
        match &self.build {
            None => {}
            Some(Build::Javac { sources, .. }) => {
                classpath.push(temporary.to_owned());
                // Per i file che il programma cerca accanto alle sue classi.
                classpath.push(sources.clone());
            }
            Some(Build::Maven { module, .. }) => {
                classpath.push(module.join("target/classes"));
                classpath.extend(read_classpath(temporary)?);
            }
            Some(Build::Gradle { .. }) => classpath = read_classpath(temporary)?,
        }
        classpath.extend(self.classpath.iter().cloned());
        let classpath = join(&classpath).map_err(|error| error.to_string())?;
        let agent = format!(
            "-agentlib:jdwp=transport=dt_socket,server=n,suspend=y,address=127.0.0.1:{port}"
        );
        let mut arguments = vec![agent];
        // Fucina legge UTF-8. Le ultime due valgono fino a Java 18.
        for name in [
            "stdout.encoding",
            "stderr.encoding",
            "sun.stdout.encoding",
            "sun.stderr.encoding",
        ] {
            arguments.push(format!("-D{name}=UTF-8"));
        }
        let program = self.java.display().to_string();
        let others = arguments.iter().chain(&self.arguments);
        let others = others.chain([&program, &self.class]);
        let length = others.map(|text| length(text)).sum::<usize>() + length(&classpath);
        let version = match length > longest {
            true => java_version(&self.java),
            false => None,
        };
        match version {
            Some(version) if version < FIRST_WITH_FILES => {
                return Err(format!(
                    "il classpath è troppo lungo per Java {version}: serve Java \
                     {FIRST_WITH_FILES} o successivo, che lo legge da un file"
                ));
            }
            // Solo ciò che viene prima della classe: dopo, `@` non indica un file.
            Some(_) => {
                let file = temporary.join(ARGUMENTS_FILE);
                let text = [b"-classpath ", &quoted(&encode(&classpath)?)[..], b"\n"].concat();
                fs::write(&file, text)
                    .map_err(|error| format!("il classpath non si può scrivere: {error}"))?;
                arguments.push(format!("@{}", file.display()));
            }
            None => arguments.extend(["-classpath".to_owned(), classpath]),
        }
        arguments.push(self.class.clone());
        arguments.extend(self.arguments.iter().cloned());
        Ok(Process {
            program,
            arguments,
            directory: self.directory.clone(),
            environment: self.environment.clone(),
            ..Process::default()
        })
    }
}

/// Quanto occupa un argomento nella riga di comando di Windows, al massimo: tra virgolette, con
/// un'altra barra davanti a ogni barra e virgoletta, e con lo spazio che lo separa.
fn length(argument: &str) -> usize {
    let escaped = argument.matches(['"', '\\']).count();
    argument.encode_utf16().count() + escaped + 3
}

/// Un valore come lo vuole un file di argomenti di Java. Lavora sui byte, come chi lo legge: in
/// alcune codifiche dell'Asia un carattere può contenere quello della barra rovesciata.
fn quoted(value: &[u8]) -> Vec<u8> {
    let mut found = vec![b'"'];
    for &byte in value {
        match byte {
            b'"' | b'\\' => found.extend([b'\\', byte]),
            b'\n' => found.extend(b"\\n"),
            b'\r' => found.extend(b"\\r"),
            _ => found.push(byte),
        }
    }
    found.push(b'"');
    found
}

/// Nella codifica del sistema, che è quella in cui `java` legge i file di argomenti.
#[cfg(not(windows))]
fn encode(text: &str) -> Result<Vec<u8>, String> {
    Ok(text.into())
}

/// Nella codifica del sistema, che è quella in cui `java` legge i file di argomenti.
#[cfg(windows)]
fn encode(text: &str) -> Result<Vec<u8>, String> {
    const UTF_8: u32 = 65001;
    /// Un carattere che non c'è è un errore, invece di diventarne uno che gli somiglia.
    const NO_BEST_FIT: u32 = 0x400;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetACP() -> u32;
        fn WideCharToMultiByte(
            page: u32,
            flags: u32,
            text: *const u16,
            length: i32,
            bytes: *mut u8,
            size: i32,
            default: *const u8,
            replaced: *mut i32,
        ) -> i32;
    }
    // SAFETY: non riceve nulla e legge solo un'impostazione.
    let page = unsafe { GetACP() };
    if page == UTF_8 || text.is_ascii() {
        return Ok(text.into());
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut bytes = vec![0; wide.len() * 4];
    let mut replaced = 0;
    let sizes = (i32::try_from(wide.len()), i32::try_from(bytes.len()));
    let (Ok(length), Ok(size)) = sizes else {
        return Err("il classpath è troppo lungo".into());
    };
    // SAFETY: i puntatori vengono da vettori vivi, con le lunghezze giuste; `default` può mancare.
    let written = unsafe {
        WideCharToMultiByte(
            page,
            NO_BEST_FIT,
            wide.as_ptr(),
            length,
            bytes.as_mut_ptr(),
            size,
            std::ptr::null(),
            &mut replaced,
        )
    };
    if written <= 0 || replaced != 0 {
        return Err(
            "il classpath contiene caratteri che Java non può leggere con la lingua di questo \
             Windows: sposta il progetto o le librerie in una cartella con un nome più semplice"
                .into(),
        );
    }
    bytes.truncate(written as usize);
    Ok(bytes)
}

/// La generazione di Java: 8, 21... `None` se non si riesce a sapere.
fn java_version(java: &Path) -> Option<u64> {
    let real = fs::canonicalize(java).unwrap_or_else(|_| java.to_owned());
    // Un JRE dentro un JDK non ha sempre il suo file `release`.
    let mut homes = real.ancestors().skip(2).take(2);
    let declared = homes.find_map(|home| sdk::release_field(home, "JAVA_VERSION"));
    let version = declared.or_else(|| {
        let process = Process {
            program: java.display().to_string(),
            arguments: vec!["-version".into()],
            directory: env::temp_dir(),
            ..Process::default()
        };
        match process::run_for(&process, PATIENCE).ok()? {
            // Per esempio `openjdk version "21.0.9" 2025-10-21`.
            Limited::Finished { stderr, .. } => {
                let (_, rest) = stderr.split_once("version \"")?;
                Some(rest.split_once('"')?.0.to_owned())
            }
            Limited::TimedOut => None,
        }
    })?;
    sdk::major(&version)
}

/// Aggiunge al modulo un'attività che compila e scrive il classpath.
const INIT_SCRIPT: &str = "\
def module = new File(System.getenv('FUCINA_MODULE')).canonicalFile
allprojects { found ->
    if (found.projectDir.canonicalFile == module) {
        found.plugins.withId('java') {
            def classpath = found.sourceSets.main.runtimeClasspath
            found.tasks.register('fucinaClasspath') {
                dependsOn classpath
                doLast {
                    new File(System.getenv('FUCINA_CLASSPATH')).setText(classpath.asPath, 'UTF-8')
                }
            }
        }
    }
}
";

fn read_classpath(temporary: &Path) -> Result<Vec<PathBuf>, String> {
    let text = fs::read_to_string(temporary.join(CLASSPATH_FILE))
        .map_err(|error| format!("la compilazione non ha dato il classpath: {error}"))?;
    // Un progetto senza dipendenze ne scrive uno vuoto.
    let paths = env::split_paths(text.trim());
    Ok(paths.filter(|path| !path.as_os_str().is_empty()).collect())
}

fn join(paths: &[PathBuf]) -> io::Result<String> {
    let joined = env::join_paths(paths)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let text = joined.into_string();
    text.map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "percorso non leggibile"))
}

/// Ciò che serve sapere dalla configurazione.
pub struct Wanted<'a> {
    pub root: &'a Path,
    pub directory: &'a Path,
    /// Un file `.java` o il nome di una classe.
    pub program: &'a str,
    pub arguments: &'a [String],
    /// Con almeno una voce, a compilare ci pensa l'utente.
    pub classpath: &'a [String],
    pub environment: &'a [(String, String)],
    /// Dove cercare i programmi.
    pub programs: &'a [PathBuf],
}

pub fn find(wanted: &Wanted) -> Result<Launch, String> {
    let Wanted {
        root,
        directory,
        program,
        ..
    } = *wanted;
    let classpath: Vec<_> = (wanted.classpath.iter())
        .map(|entry| directory.join(entry))
        .collect();
    // `*` indica tutti i jar della cartella.
    let missing = classpath
        .iter()
        .find(|entry| !entry.ends_with("*") && !entry.exists());
    if let Some(missing) = missing {
        return Err(format!(
            "la voce del classpath {} non esiste: compila prima il progetto, o correggila",
            missing.display()
        ));
    }
    let mut sources = source_folders(root, directory);
    let is_file = Path::new(program)
        .extension()
        .is_some_and(|extension| extension == "java");
    let (class, file) = if is_file {
        let file = directory.join(program);
        let text = fs::read(&file).map_err(|_| format!("{} non esiste", file.display()))?;
        let outline = outline(&String::from_utf8_lossy(&text));
        let stem = file.file_stem().unwrap_or_default().to_string_lossy();
        // `java File.java` prende la prima, ma quella con il nome del file dice di più.
        let named = outline.classes.iter().find(|name| **name == stem);
        let name = named.or(outline.classes.first()).cloned();
        let name = name.unwrap_or_else(|| stem.into_owned());
        let class = match outline.package.as_str() {
            "" => name,
            package => format!("{package}.{name}"),
        };
        (class, Some((file, outline.package)))
    } else {
        if !is_class_name(program) {
            return Err(format!(
                "«{program}» non è un file .java né una classe principale, come it.prova.Main"
            ));
        }
        (program.to_owned(), source_of(program, &sources))
    };
    // La cartella da cui parte il package del file.
    let base = file.as_ref().map(|(file, package)| {
        let folder = file.parent().unwrap_or(directory);
        package_root(folder, package).unwrap_or(folder).to_owned()
    });
    if let Some(base) = &base {
        sources.retain(|folder| folder != base);
        sources.insert(0, base.clone());
    }

    let mut build = None;
    if classpath.is_empty() || is_file {
        // Con un classpath scritto a mano il progetto è già compilato, tranne un file singolo.
        let module = module_of(root, directory, base.as_deref()).filter(|_| classpath.is_empty());
        build = match (module, &file, &base) {
            (Some(module), ..) => Some(tool(root, module, wanted.programs)?),
            (None, Some((file, _)), Some(base)) => Some(Build::Javac {
                compiler: PathBuf::new(),
                file: file.clone(),
                sources: base.clone(),
            }),
            _ => None,
        };
    }
    let mut classpath = classpath;
    if build.is_none() && classpath.is_empty() {
        let compiled = class.replace('.', "/") + ".class";
        if !directory.join(compiled).is_file() {
            return Err(format!(
                "non si trova la classe {class}, né il suo sorgente: indica il classpath nella \
                 configurazione, o la classe con il suo package"
            ));
        }
        classpath.push(directory.to_owned());
    }
    let needs_compiler = build.is_some();
    let programs = jdk(wanted, needs_compiler)?;
    let program = |name: &str| programs.join(format!("{name}{}", env::consts::EXE_SUFFIX));
    if let Some(Build::Javac { compiler, .. }) = &mut build {
        *compiler = program("javac");
    }
    Ok(Launch {
        java: program("java"),
        class,
        arguments: wanted.arguments.to_vec(),
        directory: directory.to_owned(),
        environment: wanted.environment.to_vec(),
        classpath,
        sources,
        build,
    })
}

/// La cartella con `java`, e con `javac` se serve.
fn jdk(wanted: &Wanted, needs_compiler: bool) -> Result<PathBuf, String> {
    let has = |folder: &Path, name: &str| {
        let file = folder.join(format!("{name}{}", env::consts::EXE_SUFFIX));
        file.is_file()
    };
    // La versione scelta dal progetto, poi il `PATH`, come per Esegui.
    let chosen = wanted.environment.iter().rev();
    let chosen = chosen.clone().find(|(name, _)| name == "JAVA_HOME");
    let mut folders: Vec<_> = chosen
        .map(|(_, home)| Path::new(home).join("bin"))
        .into_iter()
        .collect();
    folders.extend(wanted.programs.iter().cloned());
    if let Some(home) = env::var_os("JAVA_HOME") {
        folders.push(Path::new(&home).join("bin"));
    }
    if cfg!(target_os = "macos") {
        // Quello di sistema apre solo una finestra che propone di installare Java.
        folders.retain(|folder| folder != Path::new("/usr/bin"));
        let folder = Path::new("/usr/libexec");
        if let Some(program) = find_program("java_home", &[folder.to_owned()]) {
            let process = Process {
                program: program.display().to_string(),
                directory: folder.to_owned(),
                ..Process::default()
            };
            let answer = crate::process::run(&process);
            if answer.success {
                folders.push(Path::new(answer.stdout.trim()).join("bin"));
            }
        }
    }
    let mut only_runtime = None;
    for folder in folders.iter().filter(|folder| has(folder, "java")) {
        // Su Linux `java` può essere un collegamento, senza `javac` accanto.
        let java = folder.join(format!("java{}", env::consts::EXE_SUFFIX));
        let real = fs::canonicalize(java).ok();
        let real = real.and_then(|java| Some(java.parent()?.to_owned()));
        for folder in [Some(folder.clone()), real].into_iter().flatten() {
            if !needs_compiler || has(&folder, "javac") {
                return Ok(folder);
            }
        }
        only_runtime.get_or_insert(folder);
    }
    match only_runtime {
        Some(folder) => Err(format!(
            "in {} c'è Java ma non il compilatore javac: installa un JDK completo, o scegline uno \
             nelle versioni del progetto",
            folder.display()
        )),
        None => Err("Java non è installato: installa un JDK, per esempio da adoptium.net".into()),
    }
}

// --- Maven e Gradle ---

fn has_any(folder: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| folder.join(name).is_file())
}

fn is_module(folder: &Path) -> bool {
    folder.join("pom.xml").is_file() || has_any(folder, &GRADLE_FILES)
}

/// Il modulo di Maven o Gradle che contiene il programma. `base` è la radice del suo package.
fn module_of<'a>(root: &Path, directory: &'a Path, base: Option<&'a Path>) -> Option<&'a Path> {
    let Some(base) = base else {
        return Some(directory).filter(|folder| is_module(folder));
    };
    // Un file fuori dai sorgenti del modulo, come una prova nella radice, si compila da solo.
    let inside = base.strip_prefix(root).ok()?;
    let mut above = base.ancestors().take(inside.components().count() + 1);
    let module = above.find(|folder| is_module(folder))?;
    base.starts_with(module.join("src")).then_some(module)
}

fn tool(root: &Path, module: &Path, programs: &[PathBuf]) -> Result<Build, String> {
    let above = || {
        let folders = module.ancestors();
        folders.take_while(|folder| folder.starts_with(root))
    };
    let (is_maven, name) = match module.join("pom.xml").is_file() {
        true => (true, "Maven"),
        false => (false, "Gradle"),
    };
    let (wrapper, command) = match (is_maven, cfg!(windows)) {
        (true, false) => ("mvnw", "mvn"),
        (true, true) => ("mvnw.cmd", "mvn.cmd"),
        (false, false) => ("gradlew", "gradle"),
        (false, true) => ("gradlew.bat", "gradle.bat"),
    };
    let wrapper = above().map(|folder| folder.join(wrapper));
    let mut installed = programs.iter().map(|folder| folder.join(command));
    let program = wrapper
        .into_iter()
        .find(|path| path.is_file())
        .or_else(|| installed.find(|path| path.is_file()))
        .ok_or_else(|| {
            format!(
                "il progetto usa {name}, che non è installato: installalo, oppure compila il \
                 progetto e scrivi il classpath nella configurazione"
            )
        })?;
    let module = module.to_owned();
    if !is_maven {
        // Gradle cerca da sé la radice del progetto.
        return Ok(Build::Gradle { program, module });
    }
    let is_parent = |folder: &&Path| {
        let pom = fs::read_to_string(folder.join("pom.xml"));
        pom.is_ok_and(|pom| pom.contains("<modules>") || pom.contains("<subprojects>"))
    };
    let mut parents = above().skip(1).take_while(is_parent);
    let root = parents.by_ref().last().unwrap_or(&module).to_owned();
    Ok(Build::Maven {
        program,
        root,
        module,
    })
}

// --- Sorgenti ---

/// Le cartelle da cui partono i package: prima quelle della configurazione.
fn source_folders(root: &Path, directory: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut waiting = VecDeque::from([(directory.to_owned(), 0), (root.to_owned(), 0)]);
    let mut visited = 0;
    while let Some((folder, depth)) = waiting.pop_front() {
        visited += 1;
        if visited > MOST_FOLDERS {
            break;
        }
        let sources = SOURCE_FOLDERS.iter().map(|name| folder.join(name));
        for source in sources.filter(|source| source.is_dir()) {
            if !found.contains(&source) {
                found.push(source);
            }
        }
        if depth < DEEPEST {
            let inside = detect::subfolders(&folder).into_iter();
            let inside = inside.filter(|name| name != "src");
            waiting.extend(inside.map(|name| (folder.join(name), depth + 1)));
        }
    }
    for folder in [directory, root] {
        if !found.iter().any(|known| known == folder) {
            found.push(folder.to_owned());
        }
    }
    found
}

/// Il sorgente di una classe, con il suo package.
fn source_of(class: &str, sources: &[PathBuf]) -> Option<(PathBuf, String)> {
    let (package, name) = class.rsplit_once('.').unwrap_or(("", class));
    let name = name.split('$').next().unwrap_or(name);
    let relative = format!("{}/{name}.java", package.replace('.', "/"));
    let relative = relative.trim_start_matches('/');
    let mut files = sources.iter().map(|folder| folder.join(relative));
    // `src` contiene anche `src/main/java`, ma con un altro package.
    let file = files.find(|file| {
        fs::read(file).is_ok_and(|text| outline(&String::from_utf8_lossy(&text)).package == package)
    })?;
    Some((file, package.to_owned()))
}

/// Da `src/it/prova` a `src`, se le cartelle corrispondono al package.
pub fn package_root<'a>(folder: &'a Path, package: &str) -> Option<&'a Path> {
    let mut folder = folder;
    for part in package.rsplit('.').filter(|part| !part.is_empty()) {
        if folder.file_name()? != OsString::from(part).as_os_str() {
            return None;
        }
        folder = folder.parent()?;
    }
    Some(folder)
}

fn is_class_name(text: &str) -> bool {
    text.split('.').all(|part| {
        let mut chars = part.chars();
        let first = chars.next();
        first.is_some_and(|ch| ch.is_alphabetic() || matches!(ch, '_' | '$'))
            && chars.all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$'))
    })
}

#[derive(Debug, Default, PartialEq)]
pub struct Outline {
    /// Vuoto se manca.
    pub package: String,
    /// Le classi non contenute in altre.
    pub classes: Vec<String>,
}

/// Il package e le classi di un sorgente, saltando commenti e stringhe.
pub fn outline(source: &str) -> Outline {
    let mut found = Outline::default();
    let mut rest = source;
    let mut depth = 0_usize;
    let mut package = false;
    let mut class = false;
    // Dopo un punto `class` è un'espressione, come in `@Nota(Main.class)`.
    let mut after_dot = false;
    while let Some(first) = rest.chars().next() {
        let skip = |end: &str, start: usize| {
            let inside = rest.get(start..).unwrap_or_default();
            let end = inside.find(end).map(|index| start + index + end.len());
            &rest[end.unwrap_or(rest.len())..]
        };
        if rest.starts_with("//") {
            rest = skip("\n", 2);
            continue;
        }
        if rest.starts_with("/*") {
            rest = skip("*/", 2);
            continue;
        }
        if rest.starts_with("\"\"\"") {
            rest = skip("\"\"\"", 3);
            continue;
        }
        if matches!(first, '"' | '\'') {
            let mut escaped = false;
            let end = rest[1..].find(|ch: char| {
                let end = !escaped && (ch == first || ch == '\n');
                escaped = !escaped && ch == '\\';
                end
            });
            rest = end.map_or("", |end| &rest[end + 2..]);
            continue;
        }
        let is_name = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '$');
        if is_name(first) {
            let end = rest.find(|ch| !is_name(ch)).unwrap_or(rest.len());
            let (name, after) = rest.split_at(end);
            rest = after;
            if package {
                found.package += name;
            } else if class {
                found.classes.push(name.to_owned());
                class = false;
            } else if depth == 0 && !after_dot {
                match name {
                    "package" if found.classes.is_empty() => package = true,
                    "class" | "interface" | "enum" | "record" => class = true,
                    _ => {}
                }
            }
            after_dot = false;
            continue;
        }
        match first {
            '{' | '(' => depth += 1,
            '}' | ')' => depth = depth.saturating_sub(1),
            '.' if package => found.package.push('.'),
            ';' => package = false,
            _ => {}
        }
        if !first.is_whitespace() {
            after_dot = first == '.';
            // Un campo o un metodo che si chiama `record`.
            class = false;
        }
        rest = &rest[first.len_utf8()..];
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn sources_tell_their_package_and_classes() {
        let source = r#"// package sbagliato;
/* class No {} */
@Nota(value = Altra.class, testo = "class Finta {")
package it.prova . uno;
import java.util.*;
/** enum Mai */
public final class Prima<T> { class Dentro {} String s = "}"; char c = '"'; char d = '\''; }
record Punto(int x) { String t = """
  } class Testo {
  """; }
@interface Segno {}
enum Colore { ROSSO }
"#;
        let found = outline(source);
        assert_eq!(found.package, "it.prova.uno");
        assert_eq!(found.classes, ["Prima", "Punto", "Segno", "Colore"]);
        assert_eq!(outline("void main() { }"), Outline::default());
        // Interrotti a metà.
        for text in ["\"", "/*", "'\\", "\"\"\"", "package", "class", "\"è"] {
            outline(text);
        }
    }

    #[test]
    fn packages_match_their_folders() {
        let folder = Path::new("/a/src/it/prova");
        assert_eq!(package_root(folder, "it.prova"), Some(Path::new("/a/src")));
        assert_eq!(package_root(folder, ""), Some(folder));
        assert_eq!(package_root(folder, "it.altro"), None);
        for (name, expected) in [
            ("it.prova.Main", true),
            ("Main$Interna", true),
            ("Perché", true),
            ("", false),
            ("it..Main", false),
            ("app.jar", true),
            ("build/Main", false),
            ("-jar", false),
            ("1a", false),
        ] {
            assert_eq!(is_class_name(name), expected, "{name}");
        }
    }

    struct Project {
        _folder: tempfile::TempDir,
        root: PathBuf,
        programs: PathBuf,
    }

    impl Project {
        /// Con un JDK finto.
        fn new(files: &[(&str, &str)]) -> Self {
            let folder = tempfile::tempdir().unwrap();
            // Su macOS la cartella temporanea è un collegamento.
            let real = fs::canonicalize(folder.path()).unwrap();
            let (root, programs) = (real.join("a b"), real.join("bin"));
            fs::create_dir_all(&root).unwrap();
            for (name, text) in files {
                write(root.join(name), text);
            }
            for name in ["java", "javac"] {
                write(
                    programs.join(format!("{name}{}", env::consts::EXE_SUFFIX)),
                    "",
                );
            }
            Self {
                _folder: folder,
                root,
                programs,
            }
        }

        fn install(&self, name: &str) -> PathBuf {
            let end = match (cfg!(windows), name) {
                (false, _) => "",
                (true, "mvn") => ".cmd",
                (true, _) => ".bat",
            };
            let path = self.programs.join(format!("{name}{end}"));
            write(path.clone(), "");
            path
        }

        fn find(
            &self,
            directory: &str,
            program: &str,
            classpath: &[&str],
        ) -> Result<Launch, String> {
            let classpath: Vec<_> = classpath.iter().map(|&entry| entry.to_owned()).collect();
            // Un JAVA_HOME vero non deve contare: c'è già nel percorso dei programmi.
            find(&Wanted {
                root: &self.root,
                directory: &self.root.join(directory).components().collect::<PathBuf>(),
                program,
                arguments: &["due parole".into()],
                classpath: &classpath,
                environment: &[],
                programs: std::slice::from_ref(&self.programs),
            })
        }
    }

    const MAIN: &str = "package it.prova; class Aiuto {} class Main {}";

    #[test]
    fn a_single_file_is_compiled_apart() {
        let project = Project::new(&[
            ("src/it/prova/Main.java", MAIN),
            ("Solo.java", "class A {}"),
        ]);
        let sources = project.root.join("src");
        // Il file, la classe, e il file da un'altra cartella.
        for (directory, program) in [
            ("", "src/it/prova/Main.java"),
            ("", "it.prova.Main"),
            ("src/it", "prova/Main.java"),
        ] {
            let found = project.find(directory, program, &[]).unwrap();
            assert_eq!(found.class, "it.prova.Main");
            assert_eq!(found.sources[0], sources);
            let Some(Build::Javac {
                file,
                sources: base,
                ..
            }) = &found.build
            else {
                panic!("{found:?}");
            };
            assert_eq!(*file, sources.join("it/prova/Main.java"));
            assert_eq!(*base, sources);

            let temporary = Path::new("/t");
            let build = found.build(temporary).unwrap().unwrap();
            assert!(build.program.contains("javac") && build.arguments[0] == "-g");
            let command = found.command(temporary, 1234).unwrap();
            assert!(command.arguments[0].ends_with("suspend=y,address=127.0.0.1:1234"));
            let classpath = env::join_paths([temporary, &sources]).unwrap();
            let last = &command.arguments[command.arguments.len() - 4..];
            assert_eq!(
                last,
                [
                    "-classpath",
                    classpath.to_str().unwrap(),
                    "it.prova.Main",
                    "due parole"
                ]
            );
            // Deve passare intero attraverso la richiesta `launch`.
            let value = serde_json::to_value(&found).unwrap();
            assert_eq!(serde_json::from_value::<Launch>(value).unwrap(), found);
        }
        assert_eq!(project.find("", "Solo.java", &[]).unwrap().class, "A");
    }

    #[test]
    fn build_tools_give_the_classpath() {
        let parent = "<project><modules><module>app</module></modules></project>";
        let project = Project::new(&[
            ("pom.xml", parent),
            ("app/pom.xml", "<project/>"),
            ("app/src/main/java/it/prova/Main.java", MAIN),
            ("Prova.java", "class Prova {}"),
        ]);
        let error = project.find("", "it.prova.Main", &[]).unwrap_err();
        assert!(
            error.contains("usa Maven") && error.contains("classpath"),
            "{error}"
        );
        let maven = project.install("mvn");
        for directory in ["", "app"] {
            let found = project.find(directory, "it.prova.Main", &[]).unwrap();
            let module = project.root.join("app");
            let expected = Build::Maven {
                program: maven.clone(),
                root: project.root.clone(),
                module: module.clone(),
            };
            assert_eq!(found.build, Some(expected));
            let temporary = tempfile::tempdir().unwrap();
            let build = found.build(temporary.path()).unwrap().unwrap();
            assert_eq!(build.directory, project.root);
            assert_eq!(build.arguments[2..6], ["-pl", "app", "-am", "compile"]);
            assert!(found.command(temporary.path(), 1).is_err());
            write(temporary.path().join(CLASSPATH_FILE), "uno.jar\n");
            let command = found.command(temporary.path(), 1).unwrap();
            let expected = [module.join("target/classes"), "uno.jar".into()];
            let expected = env::join_paths(expected).unwrap();
            assert!(command.arguments.contains(&expected.into_string().unwrap()));
        }
        // Non sta tra i sorgenti di Maven.
        let alone = project.find("", "Prova.java", &[]).unwrap();
        assert!(matches!(alone.build, Some(Build::Javac { .. })));

        fs::remove_file(project.root.join("pom.xml")).unwrap();
        fs::remove_file(project.root.join("app/pom.xml")).unwrap();
        write(project.root.join("app/build.gradle.kts"), "");
        let gradle = project.install("gradle");
        let found = project.find("", "it.prova.Main", &[]).unwrap();
        let expected = Build::Gradle {
            program: gradle,
            module: project.root.join("app"),
        };
        assert_eq!(found.build, Some(expected));
    }

    #[test]
    fn a_long_classpath_goes_in_a_file() {
        let project = Project::new(&[("it/prova/Main.class", "")]);
        let mut launch = project.find("", "it.prova.Main", &[]).unwrap();
        // Una cartella `bin`, con accanto la versione.
        launch.java = project.root.join("jdk/bin/java");
        let temporary = tempfile::tempdir().unwrap();
        let file = temporary.path().join(ARGUMENTS_FILE);
        let command = |longest| launch.command_within(longest, temporary.path(), 1);

        let short = command(LONGEST_COMMAND).unwrap();
        assert!(short.arguments.contains(&"-classpath".to_owned()) && !file.exists());
        // Di una versione sconosciuta non ci si fida.
        write(launch.java.clone(), "");
        assert_eq!(command(10).unwrap(), short);

        let release = project.root.join("jdk/release");
        write(release.clone(), "JAVA_VERSION=\"1.8.0_402\"\n");
        assert_eq!(command(LONGEST_COMMAND).unwrap(), short);
        let error = command(10).unwrap_err();
        assert!(error.contains("troppo lungo per Java 8"), "{error}");
        assert!(!file.exists());

        write(release, "JAVA_VERSION=\"9.0.4\"\n");
        let long = command(10).unwrap();
        let count = long.arguments.len();
        assert_eq!(
            long.arguments[count - 3..],
            [
                format!("@{}", file.display()),
                "it.prova.Main".into(),
                "due parole".into()
            ]
        );
        assert!(!long.arguments.contains(&"-classpath".to_owned()));
        let root = project.root.display().to_string().replace('\\', "\\\\");
        let expected = format!("-classpath \"{root}\"\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), expected);
    }

    #[test]
    fn arguments_are_quoted_for_java() {
        let quote = |text: &str| String::from_utf8(quoted(text.as_bytes())).unwrap();
        assert_eq!(quote(r"C:\a b\è.jar;#x"), r#""C:\\a b\\è.jar;#x""#);
        assert_eq!(quote("a\"b'c\n"), r#""a\"b'c\n""#);
        // 表 in Shift-JIS finisce con il byte della barra rovesciata.
        assert_eq!(quoted(&[0x95, 0x5c]), [b'"', 0x95, 0x5c, 0x5c, b'"']);
        assert_eq!(encode("abc").unwrap(), b"abc");
        assert_eq!((length("ab"), length("a\\\"")), (5, 8));
    }

    #[test]
    fn a_written_classpath_needs_no_build() {
        let project = Project::new(&[
            ("pom.xml", ""),
            ("src/main/java/it/prova/Main.java", MAIN),
            ("out/it/prova/Main.class", ""),
        ]);
        let error = project.find("", "it.prova.Main", &["manca"]).unwrap_err();
        assert!(error.contains("manca non esiste"), "{error}");
        let found = project
            .find("", "it.prova.Main", &["out", "lib/*"])
            .unwrap();
        assert_eq!(found.build, None);
        assert_eq!(
            found.classpath,
            [project.root.join("out"), project.root.join("lib/*")]
        );
        assert_eq!(found.sources[0], project.root.join("src/main/java"));

        // Già compilata accanto, senza sorgenti né strumenti.
        let project = Project::new(&[("it/prova/Main.class", "")]);
        let found = project.find("", "it.prova.Main", &[]).unwrap();
        assert_eq!(found.classpath, [project.root.as_path()]);
        for (program, expected) in [
            ("it.prova.Altra", "indica il classpath"),
            ("Manca.java", "non esiste"),
            ("build/app", "non è un file .java"),
        ] {
            let error = project.find("", program, &[]).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn a_runtime_without_compiler_is_explained() {
        let project = Project::new(&[("Main.java", "class Main {}")]);
        let compiler = format!("javac{}", env::consts::EXE_SUFFIX);
        fs::remove_file(project.programs.join(compiler)).unwrap();
        let wanted = Wanted {
            root: &project.root,
            directory: &project.root,
            program: "Main.java",
            arguments: &[],
            classpath: &[],
            environment: &[],
            programs: std::slice::from_ref(&project.programs),
        };
        // Chi esegue la prova può avere JAVA_HOME, e allora si usa quello.
        if env::var_os("JAVA_HOME").is_none() && !cfg!(target_os = "macos") {
            let error = find(&wanted).unwrap_err();
            assert!(error.contains("compilatore javac"), "{error}");
        }
        assert!(jdk(&wanted, false).is_ok());
    }
}
