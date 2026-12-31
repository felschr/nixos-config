{
  config,
  pkgs,
  lib,
  ...
}:

let
  port = 8088;
  dataDir = config.services.calibre-web.dataDir;
  appDb = if lib.hasPrefix "/" dataDir then "${dataDir}/app.db" else "/var/lib/${dataDir}/app.db";
in
{
  age.secrets.calibre-web-htpasswd.file = ../secrets/calibre-web/htpasswd.age;

  # Caddy's basic_auth needs the htpasswd line split into user and hash,
  # so generate an environment file for `services.caddy.environmentFile`.
  systemd.services.caddy-environment = {
    before = [ "caddy.service" ];
    wantedBy = [ "caddy.service" ];
    serviceConfig = {
      Type = "oneshot";
      Umask = "0077";
    };
    script = ''
      printf 'CALIBRE_OPDS_USER=%s\nCALIBRE_OPDS_HASH=%s\n' \
        "$(cut -d: -f1 ${config.age.secrets.calibre-web-htpasswd.path})" \
        "$(cut -d: -f2- ${config.age.secrets.calibre-web-htpasswd.path})" \
        > /run/caddy.env
    '';
  };

  services.caddy.environmentFile = "/run/caddy.env";

  services.calibre-web = {
    enable = true;
    package = pkgs.unstable.calibre-web.overridePythonAttrs (old: {
      dependencies = old.dependencies ++ old.optional-dependencies.kobo;
    });
    group = "media";
    listen.ip = "::1";
    listen.port = port;
    options.enableBookUploading = true;
    options.enableBookConversion = true;
    options.enableKepubify = true;
    options.calibreLibrary = "/media/Books";
  };

  # Most Calibre-Web settings live in app.db, including the Kobo sync switch and
  # the external port used for generated Kobo URLs when proxy headers are absent.
  systemd.services.calibre-web.serviceConfig = {
    ExecStartPre = [
      (pkgs.writeShellScript "calibre-web-kobo-settings" ''
        ${pkgs.sqlite}/bin/sqlite3 ${appDb} "update settings set config_kobo_sync = 1, config_external_port = 443"
      '')
    ];
    # calibre's conversion workers call os.nice(), which hits the ~@resources
    # seccomp deny list; return EPERM instead of killing them with SIGSYS.
    SystemCallErrorNumber = "EPERM";
  };

  services.caddy.virtualHosts."books.felschr.com" = {
    extraConfig = ''
      encode zstd gzip
      header Strict-Transport-Security "max-age=31536000; includeSubDomains"
      @opds path /opds /opds/*
      handle @opds {
        basic_auth {
          {$CALIBRE_OPDS_USER} {$CALIBRE_OPDS_HASH}
        }
        reverse_proxy [::1]:${toString port} {
          header_up X-Scheme https
        }
      }
      handle {
        reverse_proxy [::1]:${toString port} {
          header_up X-Scheme https
        }
      }
    '';
  };
}
