use crate::{cli::Cli, core::Forest};
use anyhow::Result;
use axum::{
    Router,
    extract::{Path, State},
    response::{Html, IntoResponse},
    routing::get,
};
use indexmap::IndexMap;
use minijinja::context;
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, sync::Arc};
use tabld::model::{
    ANNOTATION_PROPERTY, CLASS, DATA_PROPERTY, DATATYPE, Graph, IndexedMemoryGraph,
    OBJECT_PROPERTY, ONTOLOGY, OWL_TYPES,
};
use tokio::net::TcpListener;

async fn get_root(State(forest): State<Arc<Forest<'static>>>) -> impl IntoResponse {
    tracing::info!("request root");
    match forest.templates.get_template("test3.html") {
        Ok(template) => match template.render({}) {
            Ok(result) => result.to_string(),
            Err(_) => "error".to_string(),
        },
        Err(_) => todo!(),
    }
}

fn get_labels(
    forest: &Forest,
    graph: &IndexedMemoryGraph,
    signature: &BTreeSet<String>,
) -> IndexMap<String, String> {
    let mut labels: IndexMap<String, String> = signature
        .iter()
        .map(|id| match graph.get(&id).and_then(|s| Some(s.label())) {
            Some(label) => (id.to_string(), label),
            None => (id.to_string(), forest.compact(id)),
        })
        .collect();
    labels.extend(
        [
            (ONTOLOGY, "Ontology"),
            (CLASS, "Class"),
            (OBJECT_PROPERTY, "Object Property"),
            (DATA_PROPERTY, "Data Property"),
            (ANNOTATION_PROPERTY, "Annotation Property"),
            (DATATYPE, "Datatype"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .filter(|(k, _)| signature.contains(k)),
    );
    labels
}

fn get_curies(forest: &Forest, signature: &BTreeSet<String>) -> IndexMap<String, String> {
    signature
        .iter()
        .map(|id| (id.to_string(), forest.compact(id)))
        .collect()
}

fn get_owl_type(forest: &Forest, graph: &IndexedMemoryGraph, iri: &str) -> impl IntoResponse {
    let owl_types: Vec<String> = OWL_TYPES
        .iter()
        .filter(|s| graph.roots(s).len() > 0)
        .map(|s| s.to_string())
        .collect();

    let mut roots: Vec<String> = graph.roots(iri);

    let mut signature: BTreeSet<String> = BTreeSet::new();
    signature.extend(owl_types.clone());
    signature.extend(roots.clone());

    let labels = get_labels(forest, graph, &signature);
    let curies = get_curies(forest, &signature);

    roots.sort_by(|a, b| labels.get(a).cmp(&labels.get(b)));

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

    let json_graph = json!({
      "@id": iri.to_string(),
      "@graph": [
        {
          "@id": iri.to_string(),
        }
      ],
      "labels": labels,
      "curies": curies,
      "predicates": {},
      "tree": tree,
    });

    match forest.templates.get_template("test2.html") {
        Ok(template) => match template.render(context! { graph => json_graph}) {
            Ok(result) => Html(result).into_response(),
            Err(err) => Html(err.to_string()).into_response(),
        },
        Err(_) => todo!(),
    }
}

async fn get_term(
    State(forest): State<Arc<Forest<'static>>>,
    Path((graph, term)): Path<(String, String)>,
) -> impl IntoResponse {
    tracing::info!("request term {graph} {term}");
    let start = std::time::Instant::now();

    let g = match forest.graphs.get(&graph) {
        Some(g) => g,
        None => return Html(format!("No such graph {graph}")).into_response(),
    };

    let mut iri = forest.expand(&term);

    if iri == ONTOLOGY {
        iri = match g.roots(ONTOLOGY).first() {
            Some(iri) => iri.to_string(),
            None => return Html(format!("No OWL Ontology found in {graph}")).into_response(),
        }
    } else if OWL_TYPES.contains(&iri.as_str()) {
        return get_owl_type(&forest, &g, &iri).into_response();
    }

    let subject = match g.get(&iri) {
        Some(subject) => subject,
        None => return Html(format!("No such subject {term} in graph {graph}")).into_response(),
    };

    let mut map: IndexMap<String, Value> = IndexMap::new();
    for (predicate, objects) in subject.predicates() {
        map.insert(predicate, json!(objects));
    }

    let mut ancestors = g.ancestors(&iri);
    ancestors.push(iri.to_string());

    let owl_type = subject.owl_type().unwrap_or(CLASS);

    let mut roots: Vec<String> = g
        .roots(owl_type)
        .into_iter()
        .filter(|s| ancestors.contains(s))
        .collect();

    let mut children = g.children(&iri);

    let owl_types: Vec<String> = OWL_TYPES
        .iter()
        .filter(|s| g.roots(s).len() > 0)
        .map(|s| s.to_string())
        .collect();
    let mut signature = subject.signature();
    signature.extend(owl_types.clone());
    signature.extend(ancestors.clone());
    signature.extend(children.clone());

    let labels = get_labels(&forest, &g, &signature);
    let curies = get_curies(&forest, &signature);

    roots.sort_by(|a, b| labels.get(a).cmp(&labels.get(b)));
    children.sort_by(|a, b| labels.get(a).cmp(&labels.get(b)));

    // Build an ancestor tree from roots by depth-first recursion into children.
    fn build_tree(
        graph: &IndexedMemoryGraph,
        ancestors: &Vec<String>,
        labels: &IndexMap<String, String>,
        nodes: &Vec<String>,
    ) -> Map<String, Value> {
        let mut tree: Map<String, Value> = Map::new();
        let mut nodes: Vec<String> = nodes.iter().cloned().collect::<Vec<String>>();
        nodes.sort_by(|a, b| labels.get(a).cmp(&labels.get(b)));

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
    let mut inner_tree = build_tree(&g, &ancestors, &labels, &roots);
    insert_children(&mut inner_tree, &iri, &children);

    let mut tree: Map<String, Value> = Map::new();
    for owl_type in owl_types {
        if subject.has_type(&owl_type) {
            tree.insert(owl_type.to_string(), inner_tree.clone().into());
        } else {
            tree.insert(owl_type.to_string(), json!({}));
        }
    }

    let json_graph = json!({
      "@id": iri.to_string(),
      "@graph": [
        {
          "@id": iri.to_string(),
        }
      ],
      "labels": labels,
      "curies": curies,
      "predicates": map,
      "tree": tree,
    });

    let result = match forest.templates.get_template("test2.html") {
        Ok(template) => match template.render(context! { graph => json_graph}) {
            Ok(result) => Html(result).into_response(),
            Err(err) => Html(err.to_string()).into_response(),
        },
        Err(_) => todo!(),
    };

    let elapsed = start.elapsed().as_millis() as usize;
    println!("elapsed {elapsed}ms");
    return result;
}

pub async fn build_app(shared_state: Arc<Forest<'static>>) -> Router {
    Router::new()
        .route("/", get(get_root))
        .route("/{graph}/{term}", get(get_term))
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
