{ ... }:

{
  services.music-assistant = {
    enable = true;
    # players (and the browser web player) fetch audio from the 8097 stream port
    openFirewall = true;
    providers = [
      "filesystem_local" # /media music library
      "jellyfin"
      "sonos"
      "hass" # HA integration and the "Sign in with Home Assistant" login provider
    ];
  };

  # DynamicUser implies ProtectSystem=strict, which leaves /tmp read-only, but
  # multi-file streams write their ffmpeg concat list there.
  systemd.services.music-assistant.serviceConfig.PrivateTmp = true;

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
