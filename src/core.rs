use indexmap::{IndexMap, IndexSet};
use minijinja::{Environment, path_loader};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use tabld::{
    model::{
        ANNOTATION_PROPERTY, CLASS, DATA_PROPERTY, DATATYPE, Graph, IndexedMemoryGraph,
        OBJECT_PROPERTY, ONTOLOGY, OWL_TYPES, Object, PLAIN, STRING, SUBCLASSOF, Subject, TYPE,
    },
    prefix::Prefixes,
    rdfxml,
};

pub struct Forest<'a> {
    pub prefixes: Prefixes,
    pub graphs: IndexMap<String, IndexedMemoryGraph>,
    pub templates: Environment<'a>,
}

impl<'a> Forest<'a> {
    pub fn load(prefix_path: &PathBuf, owl_paths: &Vec<PathBuf>) -> Self {
        let mut env = Environment::new();

        // Load default template strings at compile time.
        let templates = IndexMap::from([
            ("page.html", include_str!("templates/page.html")),
            ("tree.html", include_str!("templates/tree.html")),
            ("error.html", include_str!("templates/error.html")),
        ]);

        // Load templates dynamically if src/templates/ exists,
        // otherwise use strings from compile time.
        let dir = std::env::var("FOREST_TEMPLATES").unwrap_or("src/templates/".to_string());
        if Path::new(&dir).is_dir() {
            env.set_loader(path_loader(dir));
        };
        for (name, content) in templates {
            match env.get_template(name) {
                Ok(_) => (),
                Err(_) => env.add_template(name, content).unwrap(),
            }
        }

        let prefixes = Prefixes::load(&prefix_path).expect("read prefix file");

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
            prefixes,
            graphs,
            templates: env,
        }
    }

    // Collect labels, curies, and deprecated terms.
    pub fn fill_signature(
        &self,
        graph: &IndexedMemoryGraph,
        signature: &BTreeSet<&String>,
    ) -> (
        IndexMap<String, String>,
        IndexMap<String, String>,
        IndexSet<String>,
    ) {
        let subjects: IndexMap<String, Option<&Subject>> = signature
            .iter()
            .map(|id| (id.to_string(), graph.get(id).clone()))
            .collect();
        let mut labels = IndexMap::new();
        let mut deprecated_labels = IndexMap::new();
        let mut curies = IndexMap::new();
        let mut deprecated = IndexSet::new();
        for (iri, subject) in subjects {
            let curie = self.prefixes.compact(&iri);
            curies.insert(iri.to_string(), curie.to_string());
            match subject {
                Some(subject) => {
                    let mut name = subject.label();
                    if name == subject.name() {
                        name = curie.to_string();
                    }
                    match subject.deprecated() {
                        true => {
                            deprecated.insert(iri.to_string());
                            deprecated_labels.insert(iri.to_string(), name.to_string());
                        }
                        false => {
                            labels.insert(iri.to_string(), name.to_string());
                        }
                    }
                }
                None => {
                    labels.insert(iri.to_string(), curie.to_string());
                }
            }
        }
        labels.sort_by_cached_key(|_, v| v.to_lowercase());
        deprecated_labels.sort_by_cached_key(|_, v| v.to_lowercase());
        let builtin_labels: IndexMap<String, String> = [
            (ONTOLOGY, "Ontology"),
            (CLASS, "Class"),
            (OBJECT_PROPERTY, "Object Property"),
            (DATA_PROPERTY, "Data Property"),
            (ANNOTATION_PROPERTY, "Annotation Property"),
            (DATATYPE, "Datatype"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .filter(|(k, _)| signature.contains(k))
        .collect();
        let labels = labels
            .into_iter()
            .chain(builtin_labels)
            .chain(deprecated_labels)
            .collect();
        (labels, curies, deprecated)
    }

    pub fn get_context(&self, signature: &BTreeSet<&String>) -> Map<String, Value> {
        let prefixes: IndexSet<String> = signature
            .iter()
            .filter_map(|iri| self.prefixes.prefix(iri))
            .collect();
        let prefixes: Vec<String> = ["rdf", "rdfs", "xsd", "owl"]
            .iter()
            .map(|p| p.to_string())
            .filter(|p| prefixes.contains(p))
            .chain(prefixes.clone())
            .collect();
        let mut context = Map::new();
        for prefix in prefixes {
            context.insert(
                prefix.to_string(),
                json!({
                    "@id": self.prefixes.get(&prefix).unwrap(),
                    "@prefix": true,
                }),
            );
        }
        for predicate in [TYPE, SUBCLASSOF].iter().map(|s| s.to_string()) {
            if signature.contains(&predicate) {
                context.insert(self.prefixes.compact(&predicate), json!({"@type": "@id"}));
            }
        }
        context
    }

    pub fn get_owl_type(
        &self,
        graph: &IndexedMemoryGraph,
        iri: &str,
    ) -> Result<Map<String, Value>, String> {
        if !OWL_TYPES.contains(&iri) {
            return Err(format!(r#"No such OWL type {iri}."#));
        }

        let owl_types: Vec<String> = OWL_TYPES
            .iter()
            .filter(|s| graph.roots(s).len() > 0)
            .map(|s| s.to_string())
            .collect();

        let mut roots = graph.roots(iri);

        let mut signature: BTreeSet<&String> = BTreeSet::new();
        signature.extend(owl_types.iter());
        signature.extend(roots.iter());

        let (labels, curies, deprecated) = self.fill_signature(graph, &signature);

        roots.sort_by(|a, b| {
            labels
                .get_index_of(*a)
                .unwrap_or_default()
                .cmp(&labels.get_index_of(*b).unwrap_or_default())
        });

        let mut tree: Map<String, Value> = Map::new();
        for owl_type in owl_types {
            if iri == owl_type {
                let branch: Map<String, Value> =
                    roots.iter().map(|s| (s.to_string(), json!({}))).collect();
                tree.insert(owl_type.to_string(), branch.into());
            } else {
                tree.insert(owl_type.to_string(), json!({}));
            }
        }

        Ok(json!({
            "@id": iri.to_string(),
            "@graph": [
              {
                "@id": iri.to_string(),
              }
            ],
            "labels": labels,
            "curies": curies,
            "deprecated": deprecated,
            "predicates": {},
            "tree": tree,
        })
        .as_object()
        .unwrap()
        .clone())
    }

    fn compact_map(
        &self,
        context: &Map<String, Value>,
        map: &BTreeMap<String, BTreeSet<Object>>,
    ) -> Value {
        json!(
            map.iter()
                .map(|(p, os)| (
                    self.prefixes.compact(p),
                    self.compact_objects(context, p, &Vec::from_iter(os.iter().cloned()))
                ))
                .collect::<Map<String, Value>>()
        )
    }

    fn compact_objects(
        &self,
        context: &Map<String, Value>,
        predicate: &str,
        objects: &Vec<Object>,
    ) -> Value {
        let objects: Vec<Value> = objects
            .iter()
            .map(|o| self.compact_object(context, predicate, o))
            .collect();
        if objects.len() == 1 {
            json!(objects.first().unwrap())
        } else {
            json!(objects)
        }
    }

    fn compact_object(
        &self,
        context: &Map<String, Value>,
        predicate: &str,
        object: &Object,
    ) -> Value {
        let typed = json!({"@type": "@id"});
        let json = match object {
            Object::ID { id, .. } => {
                let p = self.prefixes.compact(&predicate);
                if context.get(&p) == Some(&typed) {
                    json!(self.prefixes.compact(id))
                } else {
                    json!({"@id": self.prefixes.compact(id)})
                }
            }
            Object::TypedLiteral {
                value, datatype, ..
            } => match datatype.as_str() {
                STRING | PLAIN => json!(value),
                _ => json!({
                    "@value": value,
                    "@type": self.prefixes.compact(datatype),
                }),
            },
            Object::LanguageLiteral {
                value, language, ..
            } => {
                json!({
                    "@value": value,
                    "@language": language,
                })
            }
            Object::List { list, .. } => self.compact_objects(context, predicate, list),
            Object::Map { content, .. } => self.compact_map(context, content),
        };
        // TODO: Maybe include annotations
        // let annotations: Vec<Value> = object
        //     .annotations()
        //     .iter()
        //     .map(|map| self.compact_map(context, map))
        //     .collect();
        // if annotations.len() > 0 {
        //     json.as_object_mut()
        //         .unwrap()
        //         .insert("@annotations".to_string(), json!(annotations));
        // }
        json
    }

    pub fn get_term_jsonld(&self, subject: &Subject) -> Result<Map<String, Value>, String> {
        let mut json: Map<String, Value> = Map::new();
        let context = self.get_context(&subject.signature());
        json.insert("@context".to_string(), context.clone().into());
        // json.insert("@id".to_string(), json!(curie));
        for (predicate, objects) in subject.predicates() {
            json.insert(
                self.prefixes.compact(&predicate),
                self.compact_objects(&context, &predicate, &Vec::from_iter(objects.into_iter())),
            );
        }
        Ok(json)
    }

    pub fn get_term(
        &self,
        graph: &IndexedMemoryGraph,
        subject: &Subject,
        iri: &str,
    ) -> Result<Map<String, Value>, String> {
        let mut map: IndexMap<String, Value> = IndexMap::new();
        for (predicate, objects) in subject.predicates() {
            map.insert(predicate, json!(objects));
        }

        let mut ancestors = graph.ancestors(&iri);
        let i = iri.to_string();
        ancestors.insert(&i);

        let owl_type = subject.owl_type().unwrap_or(CLASS);

        let mut roots: Vec<&String> = graph
            .roots(owl_type)
            .into_iter()
            .filter(|s| ancestors.contains(s))
            .collect();

        let mut children = IndexSet::from_iter(graph.children(&iri));

        let owl_types: Vec<String> = OWL_TYPES
            .iter()
            .filter(|s| graph.roots(s).len() > 0)
            .map(|s| s.to_string())
            .collect();
        let mut signature = subject.signature();
        signature.extend(owl_types.iter());
        signature.extend(ancestors.iter());
        signature.extend(children.iter());

        let (labels, curies, deprecated) = self.fill_signature(graph, &signature);

        roots.sort_by(|a, b| labels.get_index_of(*a).cmp(&labels.get_index_of(*b)));
        children.sort_by(|a, b| labels.get_index_of(*a).cmp(&labels.get_index_of(*b)));

        // Build an ancestor tree from roots by depth-first recursion into children.
        fn build_tree(
            graph: &IndexedMemoryGraph,
            ancestors: &BTreeSet<&String>,
            labels: &IndexMap<String, String>,
            nodes: &Vec<&String>,
        ) -> Map<String, Value> {
            let mut tree: Map<String, Value> = Map::new();
            let mut nodes: Vec<&String> = nodes.clone();
            nodes.sort_by(|a, b| labels.get_index_of(*a).cmp(&labels.get_index_of(*b)));

            for node in nodes.iter() {
                let cs = graph
                    .children(node)
                    .into_iter()
                    .filter(|s| ancestors.contains(*s))
                    .collect();
                tree.insert(
                    node.to_string(),
                    build_tree(graph, ancestors, labels, &cs).into(),
                );
            }
            tree
        }

        // Insert children into only the first instance of IRI in the tree.
        // WARN: This relies on preserving order in the JSON Map.
        fn insert_children(tree: &mut Map<String, Value>, iri: &str, children: &IndexSet<&String>) {
            let first_key = match tree.keys().cloned().nth(0) {
                Some(key) => key,
                None => return,
            };
            if first_key == iri {
                let branch: Map<String, Value> = children
                    .iter()
                    .map(|s| (s.to_string(), json!({})))
                    .collect();
                tree.insert(iri.to_string(), branch.into());
            } else {
                let branch = tree.get_mut(&first_key).unwrap().as_object_mut().unwrap();
                insert_children(branch, iri, children);
            }
        }
        let mut inner_tree = build_tree(&graph, &ancestors, &labels, &roots);
        insert_children(&mut inner_tree, &iri, &children);

        let mut tree: Map<String, Value> = Map::new();
        for owl_type in owl_types {
            if subject.has_type(&owl_type) {
                tree.insert(owl_type.to_string(), inner_tree.clone().into());
            } else {
                tree.insert(owl_type.to_string(), json!({}));
            }
        }

        Ok(json!({
            "@id": iri.to_string(),
            "@graph": [
              {
                "@id": iri.to_string(),
              }
            ],
            "labels": labels,
            "curies": curies,
            "deprecated": deprecated,
            "predicates": map,
            "tree": tree,
        })
        .as_object()
        .unwrap()
        .clone())
    }
}
