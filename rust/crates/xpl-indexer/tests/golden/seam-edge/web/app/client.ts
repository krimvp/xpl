import axios from "axios";
import ky from "ky";

const BASE_URL = "http://localhost:3000";
const PREFIX = "/api";
declare const apiClient: any;
declare const useSWR: any;

export function loadUser(id: string) {
  return fetch("/api/users/" + id);
}
export function saveUser(id: string) {
  return fetch(`/api/users/${id}`, { method: "POST" });
}
export function createUser(body: unknown) {
  return axios({ url: "/api/users", method: "post", data: body });
}
export function latest() {
  return axios.get(`${PREFIX}/users/latest?fresh=1#top`);
}
export function removeUser(id: string) {
  return apiClient.delete(`${BASE_URL}/api/admin/users/${id}`);
}
export function item(id: number, init: RequestInit) {
  return fetch(`${process.env.ORIGIN}/v2/items/${id}`, init);
}
export function health() {
  return useSWR("/health", (url: string) => fetch(url));
}
export function echo(word: string) {
  return ky.post("http://localhost:3000/echo/" + word);
}
export function things() {
  return fetch("https://example.com/koa/things");
}
export function elsewhere() {
  return fetch("https://github.com/koa/things");
}
export function files() {
  return fetch("/files/a/b/c.txt");
}
export function nowhere() {
  return fetch("/nothing/here");
}
export function long() {
  return fetch("/api/users", {
    method: "POST",
    headers: {
      a: "1",
      b: "2",
      c: "3",
      d: "4",
      e: "5",
      f: "6",
    },
    body: "{}",
  });
}
