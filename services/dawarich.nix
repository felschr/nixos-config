{
  config,
  ...
}:

let
  domain = "location.felschr.com";
  smtpAccount = config.programs.msmtp.accounts.default;
in
{
  services.dawarich = {
    enable = true;
    localDomain = domain;
    configureNginx = false;
    unixSocket = "/run/dawarich/web.sock";
    environment = {
      APPLICATION_PROTOCOL = "https";
      OIDC_CLIENT_ID = "dawarich";
      OIDC_ISSUER = "https://auth.felschr.com";
      OIDC_REDIRECT_URI = "https://${domain}/users/auth/openid_connect/callback";
      OIDC_PKCE_ENABLED = "true";
      OIDC_PROVIDER_NAME = "Authelia";
      ALLOW_EMAIL_PASSWORD_REGISTRATION = "false";
      ALLOW_EMAIL_PASSWORD_LOGIN = "false";
    };
    smtp = {
      inherit (smtpAccount) host port user;
      fromAddress = smtpAccount.from;
      passwordFile = config.age.secrets.smtp.path;
    };
  };

  systemd.sockets.dawarich-web.socketConfig.SocketGroup = config.services.caddy.group;

  services.caddy.virtualHosts.${domain} = {
    extraConfig = ''
      encode zstd gzip
      header Strict-Transport-Security "max-age=31536000; includeSubDomains"
      root * ${config.services.dawarich.package}/public
      @backend not file
      reverse_proxy @backend unix/${config.services.dawarich.unixSocket}
      file_server
    '';
  };
}
