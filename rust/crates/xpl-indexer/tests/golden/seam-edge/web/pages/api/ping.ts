const ping = (req, res) => res.end("pong");

export default ping;

export function callers() {
  fetch("/api/ping");
  fetch("/api/users");
  fetch("/items", { method: "POST" });
  fetch("/api/orders/3");
}
