use csv::ReaderBuilder;
use indexmap::IndexMap;
use minijinja::{Environment, path_loader};
use std::{fs::File, path::PathBuf};
use tabld::{model::IndexedMemoryGraph, rdfxml};

pub struct Forest<'a> {
    pub prefixes: IndexMap<String, String>,
    pub graphs: IndexMap<String, IndexedMemoryGraph>,
    pub templates: Environment<'a>,
}

impl<'a> Forest<'a> {
    pub fn load(prefix_path: &PathBuf, owl_paths: &Vec<PathBuf>) -> Self {
        let mut env = Environment::new();
        let dir = "src/templates/";
        if std::path::Path::new(&dir).is_dir() {
            env.set_loader(path_loader(dir));
        };

        let mut rdr = ReaderBuilder::new()
            .has_headers(true)
            .delimiter(b'\t')
            .from_reader(
                File::open(prefix_path).expect(&format!("Unable to open '{prefix_path:?}'")),
            );
        let mut records: Vec<(String, String)> = rdr
            .records()
            .into_iter()
            .filter_map(|r| match r {
                Ok(r) => Some((r.get(0).unwrap().to_string(), r.get(1).unwrap().to_string())),
                Err(_) => None,
            })
            .collect();
        records.sort_by(|(_, a), (_, b)| b.len().cmp(&a.len()));

        let mut graphs: IndexMap<String, IndexedMemoryGraph> = IndexMap::new();
        for owl_path in owl_paths {
            let rdfxml_input =
                std::fs::read_to_string(owl_path).expect(&format!("Read from file {owl_path:?}"));
            let name = owl_path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .trim_end_matches(".owl")
                .to_string();
            graphs.insert(
                name,
                rdfxml::read(&rdfxml_input)
                    .expect("Read from string")
                    .into(),
            );
        }

        Forest {
            prefixes: records.into_iter().collect(),
            graphs,
            templates: env,
        }
    }

    /// Expand a CURIE to an IRI, if possible.
    pub fn expand(&self, curie: &str) -> String {
        for (prefix, base) in self.prefixes.iter() {
            let p = format!("{prefix}:");
            if curie.starts_with(&p) {
                return curie.to_string().replace(&p, base);
            }
        }
        curie.to_string()
    }

    /// Compact an IRI to a CURIE, if possible.
    pub fn compact(&self, iri: &str) -> String {
        for (prefix, base) in self.prefixes.iter() {
            if iri.starts_with(base) {
                return iri.to_string().replace(base, &format!("{prefix}:"));
            }
        }
        iri.to_string()
    }

    /// Compact an IRI to a CURIE, if possible.
    pub fn prefix(&self, iri: &str) -> Option<String> {
        for (prefix, base) in self.prefixes.iter() {
            if iri.starts_with(base) {
                return Some(prefix.to_string());
            }
        }
        None
    }
}
