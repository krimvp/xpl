import Fastify from "fastify";

const fastify = Fastify();

fastify.get("/health", async () => ({ ok: true }));
fastify.post("/echo/:word", function echo(request) {
  return request.params;
});

export async function start(): Promise<void> {
  await fastify.listen({ port: 3000 });
}
