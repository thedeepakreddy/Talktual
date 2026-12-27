// Where the Engine Lab's bridge is, and whether that is this computer.

/** A socket address from what was typed; a web address copied from a browser will do. */
export const bridgeAddress = (typed: string): string => typed.trim().replace(/^http/i, 'ws').replace(/#.*$/, '').replace(/\/+$/, '');

/** The host of a bridge that is not on this computer: audio sent there leaves it. */
export function remoteHost(url: string): string | null {
  try {
    const { host, hostname } = new URL(url);
    return ['localhost', '127.0.0.1', '[::1]'].includes(hostname) ? null : host;
  } catch {
    return null;
  }
}
