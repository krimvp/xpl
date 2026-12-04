const Koa = require("koa");
const Router = require("@koa/router");

const app = new Koa();
const router = new Router({ prefix: "/koa" });
const plain = new Router();

function list(ctx) {}

router.get("/things", list);
plain.get("/plain/:id", list);
app.use("/mounted", plain.routes());
app.use(router.routes());
