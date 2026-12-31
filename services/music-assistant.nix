{
  config,
  inputs,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.services.music-assistant;
  ma = pkgs.unstable.music-assistant;
  sitePackages = ma.pythonPackages.python.sitePackages;

  # Add the provider to a symlinked copy of Music Assistant's package tree.
  # mass.py resolves __file__ to find the providers directory, so keep it a
  # real file; everything else can link to the original store path.
  maWithProvider = pkgs.runCommand "music-assistant-ytmusic-free" { } ''
    src="${ma}/${sitePackages}/music_assistant"
    dst="$out/${sitePackages}/music_assistant"
    mkdir -p "$dst"
    cp -rs "$src/." "$dst/"
    chmod -R u+w "$dst"
    rm "$dst/mass.py"
    cp "$src/mass.py" "$dst/mass.py"
    cp -r ${pkgs.ytmusic-free-provider}/share/ytmusic_free "$dst/providers/ytmusic_free"
  '';

  finalPackage = cfg.package.override { inherit (cfg) providers; };
  providerPythonPath =
    finalPackage.pythonPath
    + ":"
    + ma.pythonPackages.makePythonPath (
      with ma.pythonPackages;
      [
        ytmusicapi
        yt-dlp
      ]
    );
in
{
  disabledModules = [ "services/audio/music-assistant.nix" ];

  imports = [
    "${inputs.nixpkgs-unstable}/nixos/modules/services/audio/music-assistant.nix"
  ];

  services.music-assistant = {
    enable = true;
    package = ma;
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
      "soundcloud"
      "tunein" # TuneIn Radio
      # players
      "sonos"
      "airplay"
      "roku_media_assistant" # Media Assistant (Roku)
      "hass" # HA integration and the "Sign in with Home Assistant" login provider
    ];
  };

  # openFirewall only covers the 8097 stream port, not the 8095 web UI/API,
  # so the UI and setup-flow callbacks stay reachable on the LAN address
  networking.firewall.allowedTCPPorts = [ 8095 ];

  # Spotify's shared client ID is not included in nixpkgs builds, so use our own app.
  systemd.services.music-assistant.environment.MASS_APP_VAR_SPOTIFY_CLIENT_ID =
    "472d7f2d72724b4ebfeb9c3244d8ad75";

  systemd.services.music-assistant.environment.PYTHONPATH = lib.mkForce (
    "${maWithProvider}/${sitePackages}:${providerPythonPath}"
  );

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
    # Spotify Soloist's private PulseAudio daemon calls pa_drop_root() at
    # startup and aborts (SIGABRT) if setresuid/capset fail, so allow
    # @privileged too; the empty CapabilityBoundingSet and DynamicUser still
    # restrict what those calls can do.
    SystemCallFilter = lib.mkForce [
      "@system-service"
      "@privileged"
      # yt-dlp's Deno-based YouTube challenge solver needs JIT.
      "@pkey"
      "mbind"
    ];
    SystemCallErrorNumber = "EPERM";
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
