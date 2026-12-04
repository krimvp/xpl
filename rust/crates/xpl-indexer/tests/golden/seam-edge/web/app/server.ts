import express from "express";
import * as handlers from "./handlers";
import { getUser } from "./handlers";

const API = "/v2";
const EMPTY = "";
const app = express();
const router = express.Router();
const admin = express.Router();

app.use("/api", router);
router.use("/admin", admin);
router.get("/users/:id", getUser);
router.post("/users", (req, res) => {
  res.send("created");
});
router.get("/users/latest", handlers.latest);
admin.delete("/users/:id", handlers.remove);
app.get(`${API}/items/:id`, handlers.item);
app.get(`${EMPTY}/computed`, handlers.item);
app.all("*", handlers.fallback);
app.get("/files/*", handlers.files);
app.put("/api" + "/joined", handlers.item);

export default app;
