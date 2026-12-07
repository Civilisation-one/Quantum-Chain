# Publishing the CLI on the RPC server

Until GitHub Releases work, the `civ1` binaries are published at
`https://rpc.34-27-178-146.sslip.io/downloads/`: a static Linux x86_64 build (runs on any
distribution and in WSL on Windows), its checksum, and `index.html` with install instructions.

## One-time: serve /downloads from Caddy (on civ1-rpc)

Change the RPC site in `/etc/caddy/Caddyfile` so `/downloads/` is served from disk and everything
else still goes to the node:

```
rpc.34-27-178-146.sslip.io {
    encode gzip
    handle /metrics {
        respond 404
    }
    handle /downloads/* {
        root * /var/www
        file_server
    }
    handle {
        reverse_proxy 127.0.0.1:8650
    }
}
```

```sh
sudo caddy validate --config /etc/caddy/Caddyfile && sudo systemctl reload caddy
```

## Each release (on civ1-v1)

```sh
cd ~/civ1
deploy/publish-cli.sh
```

It builds with musl (installing `musl-tools` and the Rust target the first time), refuses to
publish a binary that isn't statically linked, uploads the package, and checks the page is live.
Each release is kept under a dated name as well as `civ1-linux-x86_64.tar.gz`, which always
points to the newest.
