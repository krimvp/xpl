export async function POST() {
  return fetch("/api/orders/7", { method: "DELETE" });
}
