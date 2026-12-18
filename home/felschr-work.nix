{ inputs, pkgs, ... }:

with pkgs;
{
  imports = [
    ./base.nix
    ./shell
    ./tailscale.nix
    ./editors
    ./ai.nix
    ./desktop
    ./ssh.nix
    ./git.nix
    ./element.nix
    ./signal.nix
    ./browsers
    ./planck.nix
    ./ausweisapp.nix
    ./services/easyeffects.nix
  ];

  programs.git.defaultProfile = "work";
  programs.element.profiles.work = {
    enable = true;
    autostart = true;
    badge.text = "💼";
  };

  home.packages = with pkgs; [
    # system
    gparted
    gnome-firmware
    mission-center

    # productivity
    obsidian
    libreoffice-fresh
    curtail

    # dev & admin
    pods
    # gaphor
    forgejo-cli
    gh
    jq
    nix-init
    nurl

    # security & privacy
    unstable.proton-pass
    unstable.proton-pass-cli
    unstable.proton-authenticator
    collision
    metadata-cleaner
    raider
    gnome-obfuscate
    yubikey-manager
    yubioath-flutter
    localsend
    onionshare-gui

    # entertainment
    celluloid
    unstable.music-assistant-desktop
    spotify

    # ai
    # unstable.alpaca TODO broken

    # other
    unstable.zotero
    emblem
  ];

  home.stateVersion = "25.05";
}
