# Contributing

mesimon is in beta. Please open issues: a bug, a place where the board said the wrong thing, or
a key you had to guess. [TESTING.md](TESTING.md) says what helps. If mesimon broke one of its
three promises, report it privately, as [SECURITY.md](SECURITY.md) describes.

## Pull requests

Outside pull requests are closed until a contributor agreement is in place. mesimon sells a
subscription, Remote Control, beside the Apache-2.0 core. To keep the right to relicense, **a
contributor agreement will be adopted before the first outside pull request is merged.**

## What is in this repository

mesimon's own code here is Apache-2.0 (`LICENSE`). Third-party components keep their own
licences, listed in `NOTICE`: the IBM Plex fonts in `web/mesophon/fonts` are under the SIL Open
Font License 1.1. The service behind Remote Control is a separate, private repository and is
never merged here. Its clients (`crates/mesimon-team`, `crates/mesimon-web`, `web/mesophon`) are
part of the Apache core.
