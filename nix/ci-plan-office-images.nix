# Build-only fake office. No production selector, provider override, daemon or private image input.
{ pkgs, src, dependencyConsole, imageNamespace, clientCapsule, clientManifestDigest
, initCapsule ? import ./perf-guest-capsule.nix { inherit pkgs src; }
, workerTools ? import ./worker-tools-capsule.nix { inherit pkgs src; }
# The digest of the capsule manifest the laptop images carry. The office and the deployment tool make no laptop from
# an image without this label (org.reverie.worker-tools.manifest): such an image has no tmux.
, workerToolsManifestDigest ? builtins.hashFile "sha256" "${workerTools}/opt/reverie-worker-tools/manifest.json"
, resourceHelper ? import ./docker-resource-helper.nix { inherit pkgs src; }
, backendCli ? dependencyConsole.backendNativeCli
, rustFront ? dependencyConsole.rustFront
, rustRouteHandler ? dependencyConsole.rustRouteHandler
}:
let
  validNamespace = builtins.isString imageNamespace && builtins.match "reverie-ci-plan-office-[a-f0-9]{32}" imageNamespace != null;
  digest = value: builtins.isString value && builtins.match "[a-f0-9]{64}" value != null;
  validDigest = digest clientManifestDigest && digest workerToolsManifestDigest;
  imageId = value: builtins.isString value && builtins.match "sha256:[a-f0-9]{64}" value != null;
  names = builtins.mapAttrs (_: role: imageNamespace + "-" + role) { source = "source"; worker = "worker"; helper = "helper"; control = "control"; };
  node = pkgs.nodejs_22;
  ownerStore = "${backendCli}/bin/reverie-backend";
  dockerViewerExecutables = pkgs.writeText "docker-viewer-executables.json"
    (builtins.toJSON (import ./docker-viewer-executables.nix { inherit pkgs; }));
  runtime = pkgs.runCommand "reverie-ci-plan-office-runtime" {
    nativeBuildInputs = [ node pkgs.esbuild ];
  } ''
    ${node}/bin/node --experimental-strip-types ${src}/apps/web/scripts/build-plan-office.mts \
      --source ${src} --modules ${dependencyConsole}/lib/reverie/node_modules \
      --esbuild ${pkgs.esbuild}/bin/esbuild --node ${node}/bin/node --docker ${pkgs.docker-client}/bin/docker \
      --viewer-executables ${dockerViewerExecutables} --backend ${ownerStore} --output "$out"
    # Import/CLI sanity only: --help never starts the server or admits Docker operations.
    HOME="$TMPDIR/ci-help-home" REVERIE_OWNER_STORE_BIN=${ownerStore} \
      ${node}/bin/node "$out/lib/reverie/dist/index.js" --help > "$TMPDIR/help.txt"
    grep -q 'web' "$TMPDIR/help.txt"
    test "$(head -n 1 "$out/opt/reverie-ci-plan-provider/bin/claude")" = '#!/opt/reverie-ci-plan-provider/interpreter/claude'
    test "$(readlink "$out/opt/reverie-ci-plan-provider/interpreter/claude")" = '/opt/reverie-worker-client/bin/node'
    ${node}/bin/node "$out/opt/reverie-ci-plan-provider/bin/claude" --version | grep -q 'synthetic plan fixture'
    ln -s "$out/opt/reverie-ci-plan-provider/bin/claude" "$TMPDIR/claude-alias"
    ${node}/bin/node "$TMPDIR/claude-alias" --version | grep -q 'synthetic plan fixture'
    test -f "$out/lib/reverie/test/fixtures/plan-office-canary.mjs"
    ci_baseline_refusal_exit=0
    ${node}/bin/node "$out/lib/reverie/test/fixtures/plan-office-canary.mjs" --help > "$TMPDIR/baseline-refusal.txt" 2>&1 || ci_baseline_refusal_exit=$?
    test "$ci_baseline_refusal_exit" -eq 1
    grep -Fq 'Use --contract <private reviewed fixture JSON>' "$TMPDIR/baseline-refusal.txt"

  '';
  # The office starts Claude in a laptop through `reverie-backend --claude-launch` (docs/claude-launch-selection.md)
  # and withholds the launch, exit 78, where the laptop has no such command. The shipped laptop image has it on /bin;
  # the platform puts the same native CLI there, and its closure into each laptop's private store.
  platform = pkgs.buildEnv { name = "reverie-ci-plan-worker-platform"; paths = [ pkgs.bashInteractive pkgs.coreutils pkgs.findutils pkgs.gnugrep pkgs.gnused pkgs.gawk pkgs.util-linux backendCli ]; };
  platformClosure = pkgs.closureInfo { rootPaths = [ platform ]; };
  worker = name: pkgs.dockerTools.buildLayeredImage {
    inherit name;
    tag = "latest";
    created = "1970-01-01T00:00:01Z";
    contents = [ platform ];
    fakeRootCommands = ''
      mkdir -p bin opt/reverie etc home/agent reverie_workspace scratch tmp
      cp -r ${initCapsule}/opt/reverie/perf opt/reverie/perf
      cp -r ${clientCapsule}/opt/reverie-worker-client opt/reverie-worker-client
      cp -r ${workerTools}/opt/reverie-worker-tools opt/reverie-worker-tools
      chmod u+w opt/reverie-worker-tools
      cp ${resourceHelper}/bin/reverie-docker-resources opt/reverie-worker-tools/reverie-docker-resources
      cp -r ${runtime}/opt/reverie-ci-plan-provider opt/reverie-ci-plan-provider
      # The recovery helper launches Claude through the same fixed path as on a shipped worker.
      ln -s /opt/reverie-ci-plan-provider/bin/claude bin/claude
      test "$(sha256sum opt/reverie-worker-client/manifest.json | cut -d' ' -f1)" = '${clientManifestDigest}'
      test "$(sha256sum opt/reverie-worker-tools/manifest.json | cut -d' ' -f1)" = '${workerToolsManifestDigest}'
      test -f opt/reverie-worker-tools/bin/tmux && test -x opt/reverie-worker-tools/bin/tmux
      chmod -R a-w opt/reverie opt/reverie-worker-client opt/reverie-worker-tools opt/reverie-ci-plan-provider
    '';
    config = {
      User = "1000:100"; # actual CREATE overrides with observed positive runner UID:GID
      Entrypoint = [ "/opt/reverie/perf/bin/reverie-worker-init" ];
      Cmd = [];
      WorkingDir = "/tmp";
      Env = [ "HOME=/home/agent" "PATH=/opt/reverie-ci-plan-provider/bin:/opt/reverie-worker-client/bin:/opt/reverie-worker-tools/bin:/bin" "TERMINFO=/opt/reverie-worker-tools/share/terminfo" "TERMINFO_DIRS=/opt/reverie-worker-tools/share/terminfo" "LOCALE_ARCHIVE=/opt/reverie-worker-tools/share/locale/locale-archive" "LC_ALL=C.UTF-8" ];
      Labels = { "org.reverie.worker-client.manifest" = clientManifestDigest; "org.reverie.worker-tools.manifest" = workerToolsManifestDigest; "org.reverie.worker-provider-probe" = "v1"; "org.reverie.worker-plan-init-probe" = "v1"; "org.reverie.worker-plan-source-read" = "v1"; "org.reverie.fixture" = "ci-plan-office-v1"; "org.reverie.fixture.namespace" = imageNamespace; };
    };
  };
  helperImage = import ./docker-resource-helper-image.nix { inherit pkgs; helper = resourceHelper; name = names.helper; };
  mkControl = { workerImageId, sourceImageIds, helperImageId }:
    assert imageId workerImageId && imageId helperImageId;
    assert builtins.isList sourceImageIds && builtins.length sourceImageIds > 0 && builtins.length sourceImageIds <= 32 && builtins.all imageId sourceImageIds;
    let runtimeConfiguration = {
      version = 1; purpose = "reverie-boxed-runtime-v1"; deployment = imageNamespace;
      inherit workerImageId sourceImageIds helperImageId clientManifestDigest;
      apiUrl = "http://reverie:3000";
    };
    controlConfig = {
      User = "1000:100";
      Entrypoint = [ "${node}/bin/node" "${runtime}/lib/reverie/dist/index.js" ];
      Cmd = [ "web" "--host" "0.0.0.0" "--port" "3000" ];
      WorkingDir = "/fixture";
      Env = [ "HOME=/fixture/home" "REVERIE_DATA_DIR=/fixture/data" "REVERIE_RUNTIME_BACKEND=boxed-docker-v1" "REVERIE_OWNER_SETUP=1" "REVERIE_API_URL=http://reverie:3000" "REVERIE_ALLOWED_HOSTS=reverie" "PATH=/opt/reverie-ci-plan-provider/bin:/bin"
        "REVERIE_NATIVE_FRONT_BIN=${rustFront}/bin/reverie-front"
        "REVERIE_OWNER_STORE_BIN=${ownerStore}"
        "REVERIE_RUST_ROUTE_HANDLER=${rustRouteHandler}/bin/reverie-route-handler" ];
      Labels = { "org.reverie.fixture" = "ci-plan-office-v1"; "org.reverie.fixture.namespace" = imageNamespace; };
      ExposedPorts = { "3000/tcp" = {}; };
    };
    controlBase = pkgs.dockerTools.buildLayeredImage {
      name = names.control + "-base"; tag = "latest"; created = "1970-01-01T00:00:01Z";
      contents = [ runtime node backendCli rustFront rustRouteHandler pkgs.docker-client pkgs.bashInteractive pkgs.coreutils pkgs.util-linux
        pkgs.tmux pkgs.which pkgs.gnugrep pkgs.gnused pkgs.gawk pkgs.findutils pkgs.procps ];
      fakeRootCommands = ''
        mkdir -p opt/reverie/apps bin fixture scratch tmp
        ln -s ${runtime}/lib/reverie opt/reverie/console
        ln -s ${runtime}/lib/reverie opt/reverie/apps/web
      '';
      config = controlConfig;
    };
    in import ./boxed-website-image.nix {
      inherit pkgs runtimeConfiguration clientCapsule;
      name = names.control;
      baseImage = controlBase;
      baseConfig = controlConfig;
    };
in assert validNamespace && validDigest; {
  inherit runtime platform platformClosure helperImage mkControl;
  sourceImage = worker names.source;
  workerImage = worker names.worker;
  metadata = { version = 1; purpose = "reverie-ci-plan-office-images-v1"; sourcePath = toString src; inherit imageNamespace clientManifestDigest workerToolsManifestDigest; imageNames = names; controlPort = 3000; sourceUserOverrideRequired = true; controlUserOverrideRequired = true; };
}
