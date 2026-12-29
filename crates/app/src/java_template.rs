//! I file di un progetto Java nuovo, secondo il sistema di build e le altre scelte.

use std::{fs, io, path::Path};

use developme_core::write_file;

use crate::initializr::package_of;

pub const DEFAULT_GROUP: &str = "com.example";
/// La versione per cui si compila, se non si sceglie un JDK.
pub const DEFAULT_RELEASE: u64 = 17;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Build {
    None,
    Maven,
    Gradle {
        /// `build.gradle.kts` invece di `build.gradle`.
        kotlin: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct JavaProject {
    pub build: Build,
    /// Già controllati. Senza un sistema di build non servono.
    pub group: String,
    pub artifact: String,
    /// La generazione del JDK scelto; `None` per quello del sistema.
    pub jdk: Option<u64>,
    /// Una classe con un `main`.
    pub sample: bool,
}

type File = (String, String);

impl JavaProject {
    pub fn package(&self) -> Option<String> {
        (self.build != Build::None).then(|| package_of(&self.group, ""))
    }

    /// La cartella dei sorgenti e, se c'è, la classe da mostrare.
    fn sources(&self) -> (&'static str, Option<String>) {
        let folder = match self.build {
            Build::None => "src",
            _ => "src/main/java",
        };
        let inside = self.package().map(|name| name.replace('.', "/") + "/");
        let main = format!("{folder}/{}Main.java", inside.unwrap_or_default());
        (folder, self.sample.then_some(main))
    }

    pub fn main(&self) -> Option<String> {
        self.sources().1
    }

    /// Scrive i file in `folder`, che deve essere vuota.
    pub fn write(&self, folder: &Path) -> io::Result<()> {
        let (sources, main) = self.sources();
        fs::create_dir_all(folder.join(sources))?;
        let mut files = self.build_files();
        files.extend(main.map(|main| (main, self.main_class())));
        for (path, text) in files {
            let path = folder.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            write_file(&path, &text)?;
        }
        Ok(())
    }

    fn main_class(&self) -> String {
        let package = self.package();
        let package = package.map(|name| format!("package {name};\n\n"));
        package.unwrap_or_default()
            + r#"public class Main {
    public static void main(String[] args) {
        System.out.println("Ciao!");
    }
}
"#
    }

    fn build_files(&self) -> Vec<File> {
        let file = |name: &str, text: String| (name.to_owned(), text);
        let artifact = &self.artifact;
        match self.build {
            Build::None => vec![file(".gitignore", "out/\n*.class\n".into())],
            Build::Maven => vec![
                file("pom.xml", self.pom()),
                file(".gitignore", "target/\n".into()),
            ],
            Build::Gradle { kotlin } => {
                let (suffix, quote) = if kotlin { (".kts", '"') } else { ("", '\'') };
                let settings = format!("rootProject.name = {quote}{artifact}{quote}\n");
                vec![
                    file(&format!("settings.gradle{suffix}"), settings),
                    file(&format!("build.gradle{suffix}"), self.gradle(kotlin)),
                    file(".gitignore", ".gradle/\nbuild/\n".into()),
                ]
            }
        }
    }

    fn gradle(&self, kotlin: bool) -> String {
        let quote = if kotlin { '"' } else { '\'' };
        let plugin = if self.sample { "application" } else { "java" };
        let plugin = match kotlin {
            true => plugin.to_owned(),
            false => format!("id '{plugin}'"),
        };
        let mut text = format!("plugins {{\n    {plugin}\n}}\n\n");
        if self.group != DEFAULT_GROUP {
            text += &format!("group = {quote}{}{quote}\n\n", self.group);
        }
        text += "repositories {\n    mavenCentral()\n}\n";
        if self.sample {
            let package = self.package().unwrap_or_default();
            text +=
                &format!("\napplication {{\n    mainClass = {quote}{package}.Main{quote}\n}}\n");
        }
        text
    }

    fn pom(&self) -> String {
        let Self {
            group, artifact, ..
        } = self;
        // Prima di Java 9 `javac` non conosce `--release`.
        let version = match self.jdk.unwrap_or(DEFAULT_RELEASE) {
            old @ ..9 => format!(
                "<maven.compiler.source>{old}</maven.compiler.source>\n        \
                 <maven.compiler.target>{old}</maven.compiler.target>"
            ),
            new => format!("<maven.compiler.release>{new}</maven.compiler.release>"),
        };
        let mut text = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0"
         xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:schemaLocation="http://maven.apache.org/POM/4.0.0 http://maven.apache.org/xsd/maven-4.0.0.xsd">
    <modelVersion>4.0.0</modelVersion>

    <groupId>{group}</groupId>
    <artifactId>{artifact}</artifactId>
    <version>0.1.0</version>

    <properties>
        {version}
        <project.build.sourceEncoding>UTF-8</project.build.sourceEncoding>
    </properties>
"#
        );
        if self.sample {
            let package = self.package().unwrap_or_default();
            text += &format!(
                r#"
    <build>
        <plugins>
            <plugin>
                <groupId>org.codehaus.mojo</groupId>
                <artifactId>exec-maven-plugin</artifactId>
                <version>3.5.0</version>
                <configuration>
                    <mainClass>{package}.Main</mainClass>
                </configuration>
            </plugin>
        </plugins>
    </build>
"#
            );
        }
        text + "</project>\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(build: Build, sample: bool) -> JavaProject {
        JavaProject {
            build,
            group: "it.mia-ditta.new".into(),
            artifact: "conti".into(),
            jdk: Some(21),
            sample,
        }
    }

    fn text(project: &JavaProject, name: &str) -> String {
        let files = project.build_files();
        let found = files.iter().find(|(path, _)| path == name);
        found.unwrap_or_else(|| panic!("manca {name}")).1.clone()
    }

    #[test]
    fn choices_change_the_files() {
        let maven = project(Build::Maven, true);
        let pom = text(&maven, "pom.xml");
        for wanted in [
            "<groupId>it.mia-ditta.new</groupId>",
            "<artifactId>conti</artifactId>",
            "<maven.compiler.release>21</",
            "<mainClass>it.mia_ditta._new.Main</mainClass>",
        ] {
            assert!(pom.contains(wanted), "{pom}");
        }
        let main = "src/main/java/it/mia_ditta/_new/Main.java";
        assert_eq!(maven.main().as_deref(), Some(main));
        let old = JavaProject {
            jdk: Some(8),
            ..maven
        };
        assert!(text(&old, "pom.xml").contains("<maven.compiler.source>8</"));

        let groovy = project(Build::Gradle { kotlin: false }, true);
        let build = text(&groovy, "build.gradle");
        assert!(build.contains("id 'application'") && build.contains("group = 'it.mia-ditta.new'"));
        assert!(build.contains("mainClass = 'it.mia_ditta._new.Main'"));
        assert_eq!(
            text(&groovy, "settings.gradle"),
            "rootProject.name = 'conti'\n"
        );
    }

    #[test]
    fn without_the_sample_nothing_mentions_it() {
        for build in [
            Build::None,
            Build::Maven,
            Build::Gradle { kotlin: false },
            Build::Gradle { kotlin: true },
        ] {
            let project = project(build, false);
            assert_eq!(project.main(), None);
            let folder = tempfile::tempdir().unwrap();
            project.write(folder.path()).unwrap();
            assert!(folder.path().join("src").is_dir());
            for (path, text) in project.build_files() {
                assert!(
                    !text.contains("Main") && !text.contains("application"),
                    "{path}"
                );
            }
        }
    }
}
