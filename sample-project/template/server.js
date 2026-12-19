// Tiny Notes: a deliberately small, dependency-free web app used to try Bench.
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { addNote, listNotes } from "./notes.js";

const port = Number(process.env.PORT ?? 4173);

createServer(async (req, res) => {
  if (req.method === "GET" && req.url === "/") {
    res.writeHead(200, { "content-type": "text/html" });
    res.end(await readFile(new URL("./index.html", import.meta.url)));
  } else if (req.method === "GET" && req.url === "/api/notes") {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify(listNotes()));
  } else if (req.method === "POST" && req.url === "/api/notes") {
    let body = "";
    for await (const chunk of req) body += chunk;
    try {
      const note = addNote(JSON.parse(body).text);
      res.writeHead(201, { "content-type": "application/json" });
      res.end(JSON.stringify(note));
    } catch (e) {
      res.writeHead(400, { "content-type": "application/json" });
      res.end(JSON.stringify({ error: String(e.message ?? e) }));
    }
  } else {
    res.writeHead(404);
    res.end();
  }
}).listen(port, () => console.log(`Tiny Notes on http://localhost:${port}`));
