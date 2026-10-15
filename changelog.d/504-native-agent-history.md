Agent commits now feed the native document's dirty state and chronological Undo
history through engine publication receipts. Native groups, asynchronous imports,
Save As and document replacement retain exact ownership; host selection updates
run off the main actor and wait for the actual committed revision before a new turn.
