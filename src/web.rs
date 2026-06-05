use crate::{cli::Cli, core::Forest};
use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    response::{Html, IntoResponse},
    routing::get,
};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, sync::Arc};
use tabld::model::{
    ANNOTATION_PROPERTY, CLASS, DATA_PROPERTY, DATATYPE, Graph, IndexedMemoryGraph,
    OBJECT_PROPERTY, ONTOLOGY, OWL_TYPES, Object, STRING, SUBCLASSOF, Subject, TYPE,
};
use tokio::net::TcpListener;

async fn get_root(State(forest): State<Arc<Forest<'static>>>) -> impl IntoResponse {
    tracing::info!("request root");
    match forest.templates.get_template("page.html") {
        Ok(template) => match template.render({}) {
            Ok(result) => result.to_string(),
            Err(_) => "error".to_string(),
        },
        Err(_) => todo!(),
    }
}

// Collect labels, curies, and deprecated terms.
fn fill_signature(
    forest: &Forest,
    graph: &IndexedMemoryGraph,
    signature: &BTreeSet<String>,
) -> (
    IndexMap<String, String>,
    IndexMap<String, String>,
    BTreeSet<String>,
) {
    let subjects: IndexMap<String, Option<Subject>> = signature
        .iter()
        .map(|id| (id.to_string(), graph.get(id)))
        .collect();
    let mut labels = IndexMap::new();
    let mut deprecated_labels = IndexMap::new();
    let mut curies = IndexMap::new();
    let mut deprecated = BTreeSet::new();
    for (iri, subject) in subjects {
        let curie = forest.compact(&iri);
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
    let labels = [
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
    .chain(labels)
    .chain(deprecated_labels)
    .collect();
    (labels, curies, deprecated)
}

fn get_context(forest: &Forest, signature: &BTreeSet<String>) -> Map<String, Value> {
    let prefixes: BTreeSet<String> = signature
        .iter()
        .filter_map(|iri| forest.prefix(iri))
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
                "@id": forest.prefixes.get(&prefix).unwrap(),
                "@prefix": true,
            }),
        );
    }
    for predicate in [TYPE, SUBCLASSOF] {
        if signature.contains(predicate) {
            context.insert(forest.compact(predicate), json!({"@type": "@id"}));
        }
    }
    context
}

fn get_search(
    forest: &Forest,
    graph: &IndexedMemoryGraph,
    query_params: &IndexMap<String, String>,
) -> impl IntoResponse {
    let text = query_params.get("text").unwrap();
    let matches = graph.text(text, 20);
    let results: Vec<Value> = matches
        .iter()
        // .inspect(|x| println!("{x:?}"))
        .map(|(name, iri)| {
            let mut label = graph.get(iri).unwrap().label().to_string();
            if name != &label {
                label = format!("{label} ({name})");
            }
            json!({ "id": forest.compact(iri), "label": label})
        })
        .collect();
    Json(json!(results))
}

fn get_owl_type(
    forest: &Forest,
    graph_name: &str,
    graph: &IndexedMemoryGraph,
    iri: &str,
    query_params: &IndexMap<String, String>,
) -> impl IntoResponse {
    if query_params.contains_key("text") {
        return get_search(forest, graph, query_params).into_response();
    }

    let owl_types: Vec<String> = OWL_TYPES
        .iter()
        .filter(|s| graph.roots(s).len() > 0)
        .map(|s| s.to_string())
        .collect();

    let mut roots: Vec<String> = graph.roots(iri);

    let mut signature: BTreeSet<String> = BTreeSet::new();
    signature.extend(owl_types.clone());
    signature.extend(roots.clone());

    let (labels, curies, deprecated) = fill_signature(forest, graph, &signature);

    roots.sort_by(|a, b| {
        labels
            .get_index_of(a)
            .unwrap_or_default()
            .cmp(&labels.get_index_of(b).unwrap_or_default())
    });

    let mut tree: Map<String, Value> = Map::new();
    for owl_type in owl_types {
        if iri == owl_type {
            let branch: Map<String, Value> =
                roots.iter().cloned().map(|s| (s, json!({}))).collect();
            tree.insert(owl_type.to_string(), branch.into());
        } else {
            tree.insert(owl_type.to_string(), json!({}));
        }
    }

    let curie = forest.compact(&iri);
    let context = json!({
        "page": {
            "root": "/",
        },
        "formats": {
            "JSON-LD": format!("/{graph_name}/{curie}.json"),
            "JSON-LD Pretty": format!("/{graph_name}/{curie}.pretty.json"),
        },
        "graph_name": graph_name,
        "graph": {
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
        }
    });

    match forest.templates.get_template("tree.html") {
        Ok(template) => match template.render(context) {
            Ok(result) => Html(result).into_response(),
            Err(err) => Html(err.to_string()).into_response(),
        },
        Err(_) => todo!(),
    }
}

async fn get_term(
    State(forest): State<Arc<Forest<'static>>>,
    Path((graph_name, term_id)): Path<(String, String)>,
    Query(query_params): Query<IndexMap<String, String>>,
) -> impl IntoResponse {
    tracing::info!("request term {graph_name} {term_id}: {query_params:?}");
    let start = std::time::Instant::now();

    let graph = match forest.graphs.get(&graph_name) {
        Some(g) => g,
        None => return Html(format!("No such graph {graph_name}")).into_response(),
    };

    let mut iri = forest
        .expand(&term_id)
        .trim_end_matches(".json")
        .trim_end_matches(".pretty")
        .to_string();
    // let curie = forest.compact(&iri);

    if iri == ONTOLOGY {
        iri = match graph.roots(ONTOLOGY).first() {
            Some(iri) => iri.to_string(),
            None => return Html(format!("No OWL Ontology found in {graph_name}")).into_response(),
        }
    } else if OWL_TYPES.contains(&iri.as_str()) {
        return get_owl_type(&forest, &graph_name, &graph, &iri, &query_params).into_response();
    }

    let subject = match graph.get(&iri) {
        Some(subject) => subject,
        None => {
            return Html(format!("No such subject {term_id} in graph {graph_name}"))
                .into_response();
        }
    };

    if term_id.ends_with(".json") {
        let mut json: Map<String, Value> = Map::new();
        let context = get_context(&forest, &subject.signature());
        let typed = json!({"@type": "@id"});
        json.insert("@context".to_string(), context.clone().into());
        // json.insert("@id".to_string(), json!(curie));
        for (predicate, objects) in subject.predicates() {
            let objects: Vec<Value> = objects
                .iter()
                .map(|o| match o {
                    Object::ID { id, .. } => {
                        let p = forest.compact(&predicate);
                        if context.get(&p) == Some(&typed) {
                            json!(forest.compact(id))
                        } else {
                            json!({"@id": forest.compact(id)})
                        }
                    }
                    Object::TypedLiteral {
                        value, datatype, ..
                    } => match datatype.as_str() {
                        STRING => json!(value),
                        _ => json!(o),
                    },
                    _ => json!(o),
                })
                .collect();
            if objects.len() == 1 {
                json.insert(forest.compact(&predicate), json!(objects.first().unwrap()));
            } else {
                json.insert(forest.compact(&predicate), json!(objects));
            }
        }
        if term_id.ends_with(".pretty.json") {
            return serde_json::to_string_pretty(&json)
                .unwrap_or_default()
                .into_response();
        } else if term_id.ends_with(".json") {
            return Json(json!(subject)).into_response();
        }
    }

    let mut map: IndexMap<String, Value> = IndexMap::new();
    for (predicate, objects) in subject.predicates() {
        map.insert(predicate, json!(objects));
    }

    let mut ancestors = graph.ancestors(&iri);
    ancestors.push(iri.to_string());

    let owl_type = subject.owl_type().unwrap_or(CLASS);

    let mut roots: Vec<String> = graph
        .roots(owl_type)
        .into_iter()
        .filter(|s| ancestors.contains(s))
        .collect();

    let mut children = graph.children(&iri);

    let owl_types: Vec<String> = OWL_TYPES
        .iter()
        .filter(|s| graph.roots(s).len() > 0)
        .map(|s| s.to_string())
        .collect();
    let mut signature = subject.signature();
    signature.extend(owl_types.clone());
    signature.extend(ancestors.clone());
    signature.extend(children.clone());

    let (labels, curies, deprecated) = fill_signature(&forest, graph, &signature);

    let elapsed_0 = start.elapsed().as_millis() as usize;

    roots.sort_by(|a, b| labels.get_index_of(a).cmp(&labels.get_index_of(b)));
    children.sort_by(|a, b| labels.get_index_of(a).cmp(&labels.get_index_of(b)));

    // Build an ancestor tree from roots by depth-first recursion into children.
    fn build_tree(
        graph: &IndexedMemoryGraph,
        ancestors: &Vec<String>,
        labels: &IndexMap<String, String>,
        nodes: &Vec<String>,
    ) -> Map<String, Value> {
        let mut tree: Map<String, Value> = Map::new();
        let mut nodes: Vec<String> = nodes.iter().cloned().collect::<Vec<String>>();
        nodes.sort_by(|a, b| labels.get_index_of(a).cmp(&labels.get_index_of(b)));

        for node in nodes.iter() {
            let cs = graph
                .children(node)
                .into_iter()
                .filter(|s| ancestors.contains(s))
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
    fn insert_children(tree: &mut Map<String, Value>, iri: &str, children: &Vec<String>) {
        let first_key = match tree.keys().cloned().nth(0) {
            Some(key) => key,
            None => return,
        };
        if first_key == iri {
            let branch: Map<String, Value> =
                children.iter().cloned().map(|s| (s, json!({}))).collect();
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

    let context = json!({
        "page": {
            "root": "/",
        },
        "formats": {
            "JSON-LD": format!("/{graph_name}/{term_id}.json"),
            "JSON-LD Pretty": format!("/{graph_name}/{term_id}.pretty.json"),
        },
        "graph_name": graph_name,
        "graph": {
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
        }
    });

    let elapsed_1 = start.elapsed().as_millis() as usize;
    let result = match forest.templates.get_template("tree.html") {
        Ok(template) => match template.render(context) {
            Ok(result) => Html(result).into_response(),
            Err(err) => Html(err.to_string()).into_response(),
        },
        Err(_) => todo!(),
    };

    let elapsed_2 = start.elapsed().as_millis() as usize;
    println!("elapsed {elapsed_0}ms {elapsed_1}ms {elapsed_2}ms");
    return result;
}

pub async fn build_app(shared_state: Arc<Forest<'static>>) -> Router {
    Router::new()
        .route("/", get(get_root))
        .route("/{graph_name}/{term_id}", get(get_term))
        .with_state(shared_state)
}

pub async fn app(forest: Forest<'static>, host: &str, port: &u16) -> Result<String> {
    let shared_state = Arc::new(forest);

    let app = build_app(shared_state).await;

    // Create a `TcpListener` using tokio.
    let addr = format!("{host}:{port}");
    let listener = TcpListener::bind(&addr).await.expect("valid TCP address");
    println!("Running Forest server at http://{}", listener.local_addr()?);

    // Run the server with graceful shutdown
    println!("Press Control-C to quit.");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_on_signal())
        .await
        .unwrap();

    Ok("Stopping Forest server...".into())
}

pub async fn serve(forest: Forest<'static>, _cli: &Cli, host: &str, port: &u16) -> Result<()> {
    tracing::debug!("serve({host}, {port})");
    app(forest, host, port).await?;
    Ok(())
}

// From https://github.com/tokio-rs/axum/blob/main/examples/graceful-shutdown/src/main.rs
async fn shutdown_on_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
