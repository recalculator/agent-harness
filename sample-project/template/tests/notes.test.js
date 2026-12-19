import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { addNote, listNotes, _reset } from "../notes.js";

beforeEach(() => _reset());

test("adds and lists notes", () => {
  addNote("buy milk");
  assert.deepEqual(listNotes().map((n) => n.text), ["buy milk"]);
});
