import express from "express";

test("serves its own root", async () => {
  const app = express();
  app.get("/", (req, res) => res.send("one"));
  await fetch("http://localhost/");
});

test("another test, another server", async () => {
  const app = express();
  app.get("/", function root(req, res) {
    res.send("two");
  });
  await fetch("http://localhost/");
  await fetch("/health");
});
