{
  lib,
  stdenvNoCC,
  fetchFromGitHub,
}:

stdenvNoCC.mkDerivation (finalAttrs: {
  pname = "ytmusic-free-provider";
  version = "1.2.5";

  src = fetchFromGitHub {
    owner = "sproft";
    repo = "ytmusic-free-provider";
    tag = "v${finalAttrs.version}";
    hash = "sha256-s4TE8WO3MroUo4qkZZHvJh/atlRZnTRWGTqqffZvMoM=";
  };

  patches = [ ./disable-install-packages.patch ];

  dontBuild = true;

  installPhase = ''
    runHook preInstall
    mkdir -p "$out/share/ytmusic_free"
    cp -r ytmusic_free/. "$out/share/ytmusic_free/"
    runHook postInstall
  '';

  meta = {
    description = "Unofficial YouTube Music provider for Music Assistant";
    homepage = "https://github.com/sproft/ytmusic-free-provider";
    license = lib.licenses.mit;
    platforms = lib.platforms.all;
  };
})
