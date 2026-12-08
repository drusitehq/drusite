// SPDX-License-Identifier: AGPL-3.0-or-later

// The one shell for the page: the app's (`client.shell`), or the browser's (shell.ts).

import type { CoreClient, NativeShell } from "../../core/client";
import { browserShell } from "./shell";

let made: NativeShell | null = null;

export function theShell(client: CoreClient): NativeShell {
  made ??= client.shell ?? browserShell();
  return made;
}
