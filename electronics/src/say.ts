// The one way a command writes its answer.

import { writeSync } from "node:fs";

/**
 * All of text to stdout (1) or stderr (2), and the exit code, returned; what cannot be written fails the command.
 * Never through process.stdout or process.stderr: Bun (1.4.5 and 1.5.0) makes a pipe or socket non-blocking when
 * either is read and leaves it so, and whatever shares it with this command (the caller, the next in a script) then
 * fails with EAGAIN or loses output.
 */
export function say(text: string, code = 0, fd: 1 | 2 = 1): number {
  const bytes = Buffer.from(text);
  process.exitCode = code;
  // A handler cannot run while a write waits for its reader, and the work it would clean up after is done.
  for (const signal of ["SIGTERM", "SIGINT"]) process.removeAllListeners(signal);
  for (let at = 0; at < bytes.length;) {
    try {
      at += writeSync(fd, bytes, at);
    } catch (e) {
      // Non-blocking already, by another's doing, and full.
      if ((e as NodeJS.ErrnoException).code === "EAGAIN") { Bun.sleepSync(2); continue; }
      process.exitCode = code || 1;
      if (fd === 1) console.error(`the answer could not be written: ${(e as Error).message}`);
      return code || 1;
    }
  }
  return code;
}
