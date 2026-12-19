const notes = [];

export function listNotes() {
  return notes.slice();
}

export function addNote(text) {
  // Known gap for agents to fix: empty or whitespace-only notes are accepted.
  const note = { id: notes.length + 1, text: String(text ?? ""), createdAt: new Date().toISOString() };
  notes.push(note);
  return note;
}

export function _reset() {
  notes.length = 0;
}
