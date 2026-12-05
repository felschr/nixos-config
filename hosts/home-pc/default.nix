{
  inputs,
  config,
  pkgs,
  ...
}:

{
  imports = [
    ./disk-config.nix
    ../../hardware/base.nix
    ../../hardware/bluetooth.nix
    ../../hardware/xbox.nix
    ../../hardware/probe-rs.nix
    ../../hardware/steam.nix
    ../../hardware/ledger.nix
    ../../system/desktop.nix
    ../../system/dev.nix
    ../../system/printing/home.nix
    ../../system/gaming.nix
    ../../desktop
    ../../desktop/cosmic.nix
    ../../virtualisation/containers.nix
    ../../virtualisation/podman.nix
    ../../virtualisation/libvirt.nix
    ../../modules/systemdNotify.nix
    ../../services/samba/home-pc.nix
    ../../services/restic/home-pc.nix
    ../../services/pcscd.nix
    ../../services/llm.nix
  ];

  boot.loader.systemd-boot.memtest86.enable = true;

  environment.systemPackages = with pkgs; [ android-tools ];

  programs.zsh.enable = true;

  services.openssh = {
    enable = true;
    settings = {
      KbdInteractiveAuthentication = false;
      PasswordAuthentication = false;
      PermitRootLogin = "no";
    };
  };

  services.tailscale.extraUpFlags = [
    "--accept-routes"
    "--operator=felschr"
  ];

  networking.firewall.allowedUDPPorts = [
    24727 # ausweisapp
  ];
  networking.hosts = {
    # force IPv4, see: https://github.com/transmission/transmission/issues/407
    "87.98.162.88" = [ "portcheck.transmissionbt.com" ];
  };

  services.ollama = {
    package = pkgs.unstable.ollama-rocm;
    # gfx1031 not officially supported, gfx1030 is closest
    rocmOverrideGfx = "10.3.0";
  };

  services.llama-cpp.package = pkgs.unstable.llama-cpp-rocm;
  # gfx1031 is not in ROCm's supported list; same override ollama uses
  systemd.services.llama-cpp.serviceConfig.Environment = [ "HSA_OVERRIDE_GFX_VERSION=10.3.0" ];

  age.secrets.firefox-site-data-exceptions = {
    file = ../../secrets/firefox/site-data-exceptions.toml.age;
    owner = "felschr";
    mode = "0400";
  };

  systemd.notify.enable = true;
  systemd.notify.method = "libnotify";
  systemd.notify.libnotify.user = "felschr";

  # only change this when specified in release notes
  system.stateVersion = "24.11";
}
