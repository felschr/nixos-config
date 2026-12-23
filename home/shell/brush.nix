{ lib, pkgs, ... }:

let
  shellAliases = import ./aliases.nix;
  # Brush is bash-compatible and reads ~/.bashrc, so keep Home Manager's bash
  # module generating it (along with starship, direnv, fzf, zoxide, completions)
  # and only replace the executable.
  brushBash = pkgs.runCommandLocal "brush-bash" { } ''
    mkdir -p "$out/bin"
    ln -s "${lib.getExe pkgs.brush}" "$out/bin/bash"
    ln -s "${lib.getExe pkgs.brush}" "$out/bin/brush"
  '';
in
{
  programs.bash = {
    enable = true;
    package = brushBash;
    inherit shellAliases;
    historyControl = [ "ignoredups" ];
  };

  # Replaces zsh-syntax-highlighting; brush's history hints are on by default.
  xdg.configFile."brush/config.toml".text = ''
    [ui]
    syntax-highlighting = true
  '';
}
