import { execFileSync } from "node:child_process";

/** A problem to report to whoever runs the command. */
export class Failure extends Error {}

export const sleep = (ms: number) =>
  new Promise((done) => setTimeout(done, ms));

export async function waitFor<T>(
  what: string,
  seconds: number,
  check: () => Promise<T | false | null | undefined> | T | false | null,
): Promise<T> {
  const deadline = Date.now() + seconds * 1000;
  let lastError: unknown;
  while (Date.now() < deadline) {
    try {
      const value = await check();
      if (value) return value;
    } catch (error) {
      if (error instanceof Failure) throw error;
      lastError = error;
    }
    await sleep(50);
  }
  const reason = lastError ? ` Last error: ${String(lastError)}` : "";
  throw new Failure(
    `Timed out after ${seconds}s waiting for ${what}.${reason}`,
  );
}

export const output = (command: string, args: string[]) =>
  execFileSync(command, args, { encoding: "utf8", stdio: "pipe" }).trim();
