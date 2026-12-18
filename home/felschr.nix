{ inputs, pkgs, ... }:

{
  imports = [
    ./base.nix
    ./shell
    ./tailscale.nix
    ./editors
    ./ai.nix
    ./desktop
    ./desktop/monitors.nix
    ./ssh.nix
    ./git.nix
    ./element.nix
    ./signal.nix
    ./browsers
    ./planck.nix
    ./ausweisapp.nix
    ./gaming
    ./services/easyeffects.nix
  ];

  programs.git.defaultProfile = "private";

  home.packages = with pkgs; [
    # system
    gparted
    gnome-firmware
    resources

    # productivity
    obsidian
    libreoffice-fresh
    tabbed
    curtail
    unstable.proton-drive-cli
    unstable.proton-pass-cli

    # dev & admin
    pods
    # gaphor
    forgejo-cli
    gh
    jq
    nix-init
    nurl

    # game dev
    ldtk
    pixelorama

    # entertainment
    celluloid
    unstable.music-assistant-desktop
    spot
    spotify
    unstable.calibre
    foliate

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
    magic-wormhole-rs
    localsend
    onionshare-gui
    transmission_4-gtk
    unstable.qbittorrent
    fragments

    # other
    ledger-live-desktop
    unstable.portfolio
    bottles
    unstable.zotero
    newsflash
    emblem
  ];

  home.stateVersion = "25.05";
}
