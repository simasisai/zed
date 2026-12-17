# Simasis IDE

Simasis IDE is a desktop code editor built on [Zed](https://github.com/zed-industries/zed)
v1.33.0. Its source is at https://github.com/simasisai/zed, branch `simasis`. It is a modified version and is not made, endorsed or supported by Zed Industries.

Changed from Zed: name, icon, theme and default settings; telemetry, automatic updates and
Zed sign-in are off by default; Simasis is the default agent in the agent
panel; there is a browser tab; and a folder elsewhere can be opened through a program that carries
the connection (`crates/remote/src/transport/command.rs`).

A version such as 1.33.0.1 is Zed's (1.33.0) and the number of the Simasis IDE release built on it.

## Licence

The editor is free software under the GNU General Public License, version 3 or later
(`LICENSE-GPL`), with parts under the Apache License 2.0 (`LICENSE-APACHE`), the same as Zed. You
may use, study, share and change it under those terms. It comes with no warranty.

The Simasis panel talks to a separate program, `simasis-acp`, through the open
[Agent Client Protocol](https://agentclientprotocol.com). That program and Simasis itself are
separate works with their own terms. Any other agent that speaks the protocol works in its place.

## Building

On a Mac with Xcode and Rust: `script/bundle-simasis-mac`. It first gets GPUI, Zed's interface
library, and applies `script/simasis/gpui.patch` to it; for any other build, run
`script/simasis/gpui` yourself. To include the Simasis connection, set
`SIMASIS_ACP` to the path of `simasis-acp`.
