{ pkgs, ... }:

{
  services.music-assistant = {
    enable = true;
    # players (and the browser web player) fetch audio from the 8097 stream port
    openFirewall = true;
    providers = [
      # music sources
      "filesystem_local" # /media music library
      "jellyfin" # upstream stage is "unmaintained"
      "spotify" # needs MASS_APP_VAR_SPOTIFY_CLIENT_ID, see below
      "audible"
      "pocketcasts"
      "ard_audiothek" # ARD Sounds
      "bbc_sounds" # nixpkgs lacks the auntie-sounds dep, so this one cannot load
      "soundcloud"
      # players
      "sonos"
      "hass" # HA integration and the "Sign in with Home Assistant" login provider
    ];
  };

  # openFirewall only covers the 8097 stream port, not the 8095 web UI/API,
  # so the UI and setup-flow callbacks stay reachable on the LAN address
  networking.firewall.allowedTCPPorts = [ 8095 ];

  # Spotify's shared client ID is not included in nixpkgs builds, so use our own app.
  systemd.services.music-assistant.environment.MASS_APP_VAR_SPOTIFY_CLIENT_ID =
    "472d7f2d72724b4ebfeb9c3244d8ad75";

  # Soloist renders into a private PulseAudio capture sink.
  systemd.services.music-assistant.path = [ pkgs.pulseaudio ];
  # PAVolumeController loads libpulse via ctypes.
  systemd.services.music-assistant.environment.LD_LIBRARY_PATH = "${pkgs.libpulseaudio}/lib";

  # DynamicUser implies ProtectSystem=strict, which leaves /tmp read-only, but
  # multi-file streams write their ffmpeg concat list there.
  systemd.services.music-assistant.serviceConfig = {
    PrivateTmp = true;
    ExecPaths = [ "/var/lib/music-assistant/soloist" ];
    # Soloist starts a private PulseAudio daemon using a Unix socket.
    RestrictAddressFamilies = [ "AF_UNIX" ];
    SystemCallFilter = [
      "capset"
      "setresuid"
    ];
  };

  services.caddy.virtualHosts."music.felschr.com" = {
    extraConfig = ''
      encode zstd gzip
      header Strict-Transport-Security "max-age=31536000; includeSubDomains"
      reverse_proxy 127.0.0.1:8095 {
        flush_interval -1
      }
    '';
  };
}
