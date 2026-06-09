use crate::{cli::Cli, core::Forest};
use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::get,
};
use indexmap::IndexMap;
use serde_json::{Value, json};
use std::sync::Arc;
use tabld::model::{Graph, IndexedMemoryGraph, ONTOLOGY, OWL_TYPES};
use tokio::net::TcpListener;

fn get_404(forest: &Forest, message: &str) -> impl IntoResponse {
    let context = json!({
        "page": {
            "root": "/",
        },
        "status": "404 Not Found",
        "message": message,
    });
    let result = match forest
        .templates
        .get_template("error.html")
        .expect("error.html to exist")
        .render(context)
    {
        Ok(result) => Html(result).into_response(),
        Err(err) => Html(err.to_string()).into_response(),
    };
    (StatusCode::NOT_FOUND, result).into_response()
}

fn get_500(forest: &Forest, message: &str) -> impl IntoResponse {
    tracing::error!("Server error: {message}");
    let context = json!({
        "page": {
            "root": "/",
        },
        "status": "500 Internal Server Error",
        "message": message,
    });
    let result = match forest
        .templates
        .get_template("error.html")
        .expect("error.html to exist")
        .render(context)
    {
        Ok(result) => Html(result).into_response(),
        Err(err) => Html(err.to_string()).into_response(),
    };
    (StatusCode::INTERNAL_SERVER_ERROR, result).into_response()
}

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

fn get_search(
    forest: &Forest,
    graph: &IndexedMemoryGraph,
    query_params: &IndexMap<String, String>,
) -> impl IntoResponse {
    let text = query_params.get("text").unwrap();
    let matches = graph.text(text, 20);
    let results: Vec<Value> = matches
        .iter()
        .map(|(name, iri)| {
            let mut label = graph.get(iri).unwrap().label().to_string();
            if name != &label {
                label = format!("{label} ({name})");
            }
            json!({ "id": forest.prefixes.compact(iri), "label": label})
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
    let start = std::time::Instant::now();

    if query_params.contains_key("text") {
        return get_search(forest, graph, query_params).into_response();
    }

    let result = match forest.get_owl_type(graph, iri) {
        Ok(result) => result,
        Err(message) => return get_404(forest, &message).into_response(),
    };

    let curie = forest.prefixes.compact(&iri);
    let context = json!({
        "page": {
            "root": "/",
        },
        "formats": {
            "JSON-LD": format!("/{graph_name}/{curie}.json"),
            "JSON-LD Pretty": format!("/{graph_name}/{curie}.pretty.json"),
        },
        "graph_name": graph_name,
        "graph": result,
    });

    let result = match forest.templates.get_template("tree.html") {
        Ok(template) => match template.render(context) {
            Ok(result) => Html(result).into_response(),
            Err(err) => Html(err.to_string()).into_response(),
        },
        Err(_) => todo!(),
    };

    let elapsed = start.elapsed().as_millis() as usize;
    tracing::debug!("elapsed {elapsed}ms");
    return result;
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
        None => {
            return get_404(&forest, &format!(r#"No such graph "{graph_name}"."#)).into_response();
        }
    };
    let mut iri = forest
        .prefixes
        .expand(&term_id)
        .trim_end_matches(".json")
        .trim_end_matches(".pretty")
        .to_string();
    // let curie = forest.compact(&iri);

    if iri == ONTOLOGY {
        iri = match graph.roots(ONTOLOGY).first() {
            Some(iri) => iri.to_string(),
            None => {
                return get_404(
                    &forest,
                    &format!(r#"No OWL Ontology found in "{graph_name}"."#),
                )
                .into_response();
            }
        }
    } else if OWL_TYPES.contains(&iri.as_str()) {
        return get_owl_type(&forest, &graph_name, &graph, &iri, &query_params).into_response();
    }

    let subject = match graph.get(&iri) {
        Some(subject) => subject,
        None => {
            return get_404(
                &forest,
                &format!(r#"No such subject "{term_id}" in graph "{graph_name}"."#),
            )
            .into_response();
        }
    };

    if term_id.ends_with(".json") {
        let json = forest.get_term_jsonld(&subject);
        if term_id.ends_with(".pretty.json") {
            return serde_json::to_string_pretty(&json)
                .unwrap_or_default()
                .into_response();
        } else if term_id.ends_with(".json") {
            return Json(json!(subject)).into_response();
        }
    }

    let result = match forest.get_term(graph, &subject, &iri) {
        Ok(result) => result,
        Err(message) => return get_404(&forest, &message).into_response(),
    };

    let context = json!({
        "page": {
            "root": "/",
        },
        "formats": {
            "JSON-LD": format!("/{graph_name}/{term_id}.json"),
            "JSON-LD Pretty": format!("/{graph_name}/{term_id}.pretty.json"),
        },
        "graph_name": graph_name,
        "graph": result,
    });

    let elapsed_1 = start.elapsed().as_millis() as usize;
    let result = match forest
        .templates
        .get_template("tree.html")
        .expect("tree.html template to exist")
        .render(context)
    {
        Ok(result) => Html(result).into_response(),
        Err(err) => get_500(&forest, &err.to_string()).into_response(),
    };

    let elapsed_2 = start.elapsed().as_millis() as usize;
    tracing::debug!("elapsed {elapsed_1}ms {elapsed_2}ms");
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
