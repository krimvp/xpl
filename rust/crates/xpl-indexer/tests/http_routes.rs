//! Port of `packages/indexer/test/http-routes.test.ts`.
//!
//! Web requests linked to the server routes that answer them (`Reference.kind: "request"`): a call site with a
//! literal or template path, matched by method and normalised path against the routes the same repository
//! defines.
//!
//! `seam_case` stands in for `indexFiles`: it runs the port on what TypeScript's HTTP pass (and its resolver
//! and resource pass) was given for the files of the test, fails where an answer differs from TypeScript's,
//! and returns the references of TypeScript's index for the assertions below (`tests/common/mod.rs`). When
//! `build_index` is ported, `seam_case` gives way to it.

mod common;

use std::collections::BTreeSet;

use common::seam_case;

fn requests(files: &[(&str, String)]) -> Vec<String> {
    let index = seam_case(files);
    let refs: Vec<_> = index
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "request")
        .collect();
    let resolutions: BTreeSet<&str> = refs.iter().map(|r| r.resolution.as_str()).collect();
    let heuristic = if refs.is_empty() {
        BTreeSet::new()
    } else {
        BTreeSet::from(["heuristic"])
    };
    assert_eq!(resolutions, heuristic);
    index.ref_triples(Some("request"))
}

// ─── web requests to server routes ───
#[test]
fn ts_fetch_and_axios_calls_reach_express_handlers_through_a_router_mounted_under_a_prefix() {
    assert_eq!(
      requests(&[
        ("server/app.ts", [
          r#"import express from "express";"#,
          r#"import orders from "./orders";"#,
          "const app = express();",
          r#"app.use("/api/orders", orders);"#,
          r#"app.get("/health", (req, res) => res.send("ok"));"#,
        ].join("\n")),
        ("server/orders.ts", [
          r#"import { Router } from "express";"#,
          "const router = Router();",
          "export function listOrders(req, res) {}",
          "export function getOrder(req, res) {}",
          "export function latestOrder(req, res) {}",
          r#"router.get("/", listOrders);"#,
          r#"router.get("/latest", latestOrder);"#,
          r#"router.get("/:id", getOrder);"#,
          r#"router.post("/", (req, res) => {});"#,
          "export default router;",
        ].join("\n")),
        ("web/api.ts", [
          r#"import axios from "axios";"#,
          r#"export function loadOrders() { return fetch("/api/orders?limit=10"); }"#,
          "export function loadOrder(id: string) { return axios.get(`/api/orders/${id}`); }",
          r#"export function loadLatest() { return axios.get("/api/orders/latest"); }"#,
          r#"export function createOrder(o) { return fetch("http://localhost:3000/api/orders/", { method: "POST", body: o }); }"#,
          "export function ping() { return fetch(`${BASE}/health`); }",
          r#"export function other() { return fetch("https://api.github.com/api/orders"); }"#,
          r#"export function wrongMethod() { return axios.delete("/api/orders"); }"#,
        ].join("\n")),
      ]),
    [
      "web/api.ts#loadOrders -> server/orders.ts#listOrders (request)",
      "web/api.ts#loadOrder -> server/orders.ts#getOrder (request)",
      "web/api.ts#loadLatest -> server/orders.ts#latestOrder (request)",
      "web/api.ts#createOrder -> server/orders.ts# (request)",
      "web/api.ts#ping -> server/app.ts# (request)",
    ]);
}

#[test]
fn a_route_a_test_serves_answers_the_requests_of_that_test_only_ky_s_tests_each_serve() {
    assert_eq!(
      requests(&[
        ("test/main.ts", [
          r#"test("timeout option", async () => {"#,
          r#"  server.get("/", (request, response) => response.end("ok"));"#,
          r#"  await ky.get("https://example.com/");"#,
          "});",
          r#"test("retry option", async () => {"#,
          r#"  server.get("/", (request, response) => response.end("ok"));"#,
          r#"  await ky.get("https://example.com/");"#,
          "});",
          "",
        ].join("\n")),
        ("test-d/names.ts", "void ky(\"https://example.com/\");\n".to_string()),
        ("src/server.ts", "app.get(\"/health\", (req, res) => res.send(\"ok\"));\n".to_string()),
        ("test/health.ts",
          "test(\"health\", async () => { await ky.get(\"https://example.com/health\"); });\n".to_string()),
      ]),
    [
      // (a request to its own test's server is a reference of the test to itself: none)
      "test/health.ts#health -> src/server.ts# (request)",
    ]);
}

#[test]
fn a_path_built_on_a_string_constant_of_its_file_is_read_through_it_a_single_page_catch_all_answers_nothing(
) {
    // As in a FastAPI backend serving a Next.js export: the fallback route returns index.html for any path.
    assert_eq!(
      requests(&[
        ("backend/main.py", [
          "from fastapi import FastAPI",
          "from routes.chat import router as chat_router",
          "app = FastAPI()",
          "app.include_router(chat_router)",
          r#"@app.get("/{full_path:path}")"#,
          "def serve_spa(full_path: str):",
          "    return full_path",
        ].join("\n")),
        ("backend/routes/chat.py", [
          "from fastapi import APIRouter",
          r#"router = APIRouter(prefix="/api/chat")"#,
          r#"@router.get("/greeting")"#,
          "def greeting():",
          "    return 1",
          r#"@router.post("/message")"#,
          "def message():",
          "    return 2",
        ].join("\n")),
        ("frontend/chatApi.ts", [
          "const API_BASE = '/api/chat';",
          "export function getGreeting() { return fetch(`${API_BASE}/greeting`); }",
          r#"export function sendMessage(m) { return fetch(`${API_BASE}/message`, { method: "POST", body: m }); }"#,
          "export function missing() { return fetch('/api/nothing/here'); }",
        ].join("\n")),
      ]),
    [
      "frontend/chatApi.ts#getGreeting -> backend/routes/chat.py#greeting (request)",
      "frontend/chatApi.ts#sendMessage -> backend/routes/chat.py#message (request)",
    ]);
}

#[test]
fn ts_next_js_route_files_and_pages_api_handlers_answer_fetch_calls_and_swr_keys() {
    assert_eq!(
        requests(&[
            (
                "app/api/orders/[id]/route.ts",
                [
                    "export async function GET(req: Request) { return Response.json({}); }",
                    "export async function DELETE(req: Request) { return new Response(null); }",
                ]
                .join("\n")
            ),
            (
                "app/(shop)/api/cart/route.ts",
                "export const POST = async () => new Response(null);".to_string()
            ),
            (
                "pages/api/users/index.ts",
                "export default function handler(req, res) { res.json([]); }".to_string()
            ),
            (
                "components/Order.tsx",
                [
                    r#"import useSWR from "swr";"#,
                    "export function Order({ id }) {",
                    "  const { data } = useSWR(`/api/orders/${id}`, fetcher);",
                    r#"  const remove = () => fetch(`/api/orders/${id}`, { method: "DELETE" });"#,
                    r#"  const add = () => fetch("/api/cart", { method: "POST" });"#,
                    r#"  const users = () => fetch("/api/users");"#,
                    "  return null;",
                    "}",
                ]
                .join("\n")
            ),
        ]),
        [
            "components/Order.tsx#Order -> app/api/orders/[id]/route.ts#GET (request)",
            "components/Order.tsx#Order.remove -> app/api/orders/[id]/route.ts#DELETE (request)",
            "components/Order.tsx#Order.add -> app/(shop)/api/cart/route.ts#POST (request)",
            "components/Order.tsx#Order.users -> pages/api/users/index.ts#handler (request)",
        ]
    );
}

#[test]
fn python_requests_and_httpx_calls_reach_fastapi_and_flask_handlers_router_and_blueprint_prefixes_included(
) {
    assert_eq!(
        requests(&[
            (
                "api/items.py",
                [
                    "from fastapi import APIRouter",
                    r#"router = APIRouter(prefix="/items")"#,
                    r#"@router.get("/{item_id}")"#,
                    "def read_item(item_id: int):",
                    "    return {}",
                ]
                .join("\n")
            ),
            (
                "api/main.py",
                [
                    "from fastapi import FastAPI",
                    "from api.items import router as items_router",
                    "app = FastAPI()",
                    r#"app.include_router(items_router, prefix="/api")"#,
                ]
                .join("\n")
            ),
            (
                "users/views.py",
                [
                    "from flask import Blueprint",
                    r#"bp = Blueprint("users", __name__, url_prefix="/users")"#,
                    r#"@bp.route("/<int:uid>", methods=["DELETE"])"#,
                    "def delete_user(uid):",
                    r#"    return """#,
                ]
                .join("\n")
            ),
            (
                "client.py",
                [
                    "import requests, httpx",
                    "def fetch_item(item_id):",
                    r#"    return requests.get(f"http://localhost:8000/api/items/{item_id}")"#,
                    "def remove_user(uid):",
                    r#"    return httpx.delete(f"/users/{uid}")"#,
                    "def wrong(uid):",
                    r#"    return httpx.get(f"/users/{uid}")"#,
                ]
                .join("\n")
            ),
        ]),
        [
            "client.py#fetch_item -> api/items.py#read_item (request)",
            "client.py#remove_user -> users/views.py#delete_user (request)",
        ]
    );
}

#[test]
fn go_net_http_clients_reach_net_http_gin_and_chi_handlers_groups_and_sub_routes_included() {
    assert_eq!(
        requests(&[
            (
                "server/main.go",
                [
                    "package main",
                    r#"import "net/http""#,
                    "func getOrder(w http.ResponseWriter, r *http.Request) {}",
                    "func main() {",
                    "\tmux := http.NewServeMux()",
                    "\tmux.HandleFunc(\"GET /orders/{id}\", getOrder)",
                    "}",
                ]
                .join("\n")
            ),
            (
                "server/gin.go",
                [
                    "package main",
                    r#"import "github.com/gin-gonic/gin""#,
                    "func createOrder(c *gin.Context) {}",
                    "func routes() {",
                    "\tr := gin.Default()",
                    "\tapi := r.Group(\"/api\")",
                    "\tapi.POST(\"/orders\", createOrder)",
                    "}",
                ]
                .join("\n")
            ),
            (
                "server/chi.go",
                [
                    "package main",
                    r#"import "github.com/go-chi/chi/v5""#,
                    "func getUser(w http.ResponseWriter, r *http.Request) {}",
                    "func chiRoutes(r chi.Router) {",
                    "\tr.Route(\"/v1\", func(r chi.Router) {",
                    "\t\tr.Get(\"/users/{id}\", getUser)",
                    "\t})",
                    "}",
                ]
                .join("\n")
            ),
            (
                "client/client.go",
                [
                    "package client",
                    r#"import ("fmt"; "net/http")"#,
                    r#"func Order(id string) { http.Get("http://localhost:8080/orders/" + id) }"#,
                    r#"func Create() { http.NewRequest(http.MethodPost, "/api/orders", nil) }"#,
                    r#"func User(id string) { http.Get(fmt.Sprintf("/v1/users/%s", id)) }"#,
                    r#"func Wrong() { http.Get("/api/orders") }"#,
                ]
                .join("\n")
            ),
        ]),
        [
            "client/client.go#Order -> server/main.go#getOrder (request)",
            "client/client.go#Create -> server/gin.go#createOrder (request)",
            "client/client.go#User -> server/chi.go#getUser (request)",
        ]
    );
}
