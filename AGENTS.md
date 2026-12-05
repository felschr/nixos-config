# AGENTS.md

This file provides guidance to AI coding agents when working with code in this repository.

## What this is

Felix Schröter's personal NixOS configuration flake, managing several NixOS hosts, two OpenWrt routers, and standalone home-manager profiles, all from one repo using `flake-parts`.

## Common commands

Rebuild the local system:
```sh
sudo nixos-rebuild switch
```

Rebuild and deploy to a remote host:
```sh
sudo nixos-rebuild switch --flake '/etc/nixos#<host>' --target-host user@hostname --use-remote-sudo
```

Deploy `home-server` via deploy-rs (see `deploy.nodes.home-server` in `hosts/flake-module.nix`):
```sh
nix run .#deploy -- .#home-server
```

Check the whole flake (evaluates all outputs, runs the pre-commit hook check and deploy-rs checks):
```sh
nix flake check
```

Build a specific output (mirrors what `.forgejo/workflows/test.yml` runs in CI):
```sh
nix build .#nixosConfigurations.<host>.config.system.build.toplevel   # home-pc, home-server, cmdframe
nix build .#homeConfigurations.<user>.activationPackage               # felschr, felschr-server, felschr-work
nix build .#deconz                                                    # custom package
```

Build an OpenWrt router image:
```sh
nix build .#legacyPackages.x86_64-linux.doctr      # or .penguin
```

Format Nix files / lint shell scripts (also runs automatically via the `pre-commit` git hook, installed by `direnv`/`nix develop`):
```sh
nix fmt                 # format the whole tree
nixfmt <file>.nix       # format a single file
shellcheck <file>.sh
```

Enter the dev shell (provides the pre-commit hook setup):
```sh
nix develop
```
This repo uses `direnv` (`.envrc` runs `use flake`), so shells are usually loaded automatically on `cd`.

Update flake inputs:
```sh
nix flake update            # all inputs
nix flake update <input>    # a single input
```

There is no test suite beyond `nix flake check` / the CI builds above — correctness is verified by successfully evaluating and building the relevant `nixosConfigurations`/`homeConfigurations` output.

## Design

Flake layout, host composition, home-manager profiles, secrets, OpenWrt hosts, CI, networking quirks and the OpenCode service are documented in [DESIGN.md](DESIGN.md). Read it before changing flake structure, host modules, secrets or networking.
