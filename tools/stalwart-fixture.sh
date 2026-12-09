#!/usr/bin/env bash
# tools/stalwart-fixture.sh up|down [version]
# A disposable Stalwart 1.x in Docker for mdmail's ignored live tests (docs/UPSTREAM.md).
#   up      start the official image (default: the Stalwart version in spec/upstream.toml), create
#           the barbican.test domain and the alice/bob accounts with fresh random passwords, make
#           Bob's S/MIME test certificate, and write the test settings to $DIR/fixture.env
#   down    remove the container, its volumes and $DIR
# Settings (environment): STALWART_FIXTURE_PORT (default 18090, bound to 127.0.0.1 only),
# STALWART_FIXTURE_NAME (default mdmail-stalwart-<port>), STALWART_FIXTURE_DIR (default
# ${RUNNER_TEMP:-${TMPDIR:-/tmp}}/mdmail-stalwart-<port>). On GitHub Actions the settings also go
# to $GITHUB_ENV and the passwords are masked. Nothing here is a fixed secret: every run makes new
# passwords, and they live only in the container and $DIR (mode 700).
#
# How Stalwart 1.x is set up without its web UI: the image boots in bootstrap mode while
# /etc/stalwart/config.json is missing, so a config.json naming a RocksDB data store is copied in
# first and the server starts normally (registry defaults: HTTP on 8080). STALWART_RECOVERY_ADMIN
# gives the admin credential; the domain and the accounts are made through the registry objects of
# Stalwart's JMAP API (x:Domain/set, x:Account/set). Archive folders and the rate limit: see below.
set -euo pipefail

cmd=${1:-}
here=$(cd "$(dirname "$0")" && pwd)
port=${STALWART_FIXTURE_PORT:-18090}
name=${STALWART_FIXTURE_NAME:-mdmail-stalwart-$port}
dir=${STALWART_FIXTURE_DIR:-${RUNNER_TEMP:-${TMPDIR:-/tmp}}/mdmail-stalwart-$port}
url=http://127.0.0.1:$port

die() { echo "stalwart-fixture: $*" >&2; exit 1; }

recorded_version() {
    # [stalwart] version = "vX.Y.Z" in spec/upstream.toml
    awk -F'"' '/^\[/{s=($0=="[stalwart]")} s&&/^version *=/{print $2; exit}' "$here/../spec/upstream.toml"
}

down() {
    docker rm -f -v "$name" >/dev/null 2>&1 || true
    rm -rf "$dir"
}

wait_ready() {
    for _ in $(seq 1 60); do
        curl -sf -m 5 -u "admin:$admin_pw" -o /dev/null "$url/jmap/session" && return 0
        sleep 1
    done
    docker logs "$name" >&2 || true
    die "Stalwart $1 did not answer on $url"
}

jmap_admin() {
    curl -sS --fail-with-body -m 30 -u "admin:$admin_pw" -H 'Content-Type: application/json' \
        --data-binary @- "$url/jmap/"
}

up() {
    local version=${1:-$(recorded_version)}
    [ -n "$version" ] || die "no Stalwart version given or recorded"
    for tool in docker openssl curl; do command -v "$tool" >/dev/null || die "needs $tool"; done
    down
    mkdir -p "$dir" && chmod 700 "$dir"

    admin_pw=$(openssl rand -hex 20)
    local alice_pw bob_pw
    alice_pw=$(openssl rand -hex 20)
    bob_pw=$(openssl rand -hex 20)
    printf '{"@type":"RocksDb","path":"/var/lib/stalwart/data"}' > "$dir/config.json"

    local image=stalwartlabs/stalwart:$version tries
    for tries in 1 2 3; do docker pull -q "$image" >/dev/null && break; [ "$tries" = 3 ] && die "cannot pull $image"; sleep 10; done
    docker create --name "$name" -p "127.0.0.1:$port:8080" \
        -e "STALWART_RECOVERY_ADMIN=admin:$admin_pw" -e "STALWART_PUBLIC_URL=$url" \
        -e STALWART_HOSTNAME=mail.barbican.test "$image" >/dev/null
    docker cp "$dir/config.json" "$name:/etc/stalwart/config.json"
    docker start "$name" >/dev/null

    wait_ready "$version"

    # One request: the domain, then both accounts in it (#domain is the creation reference). The
    # live suite sends well over Stalwart's default 1000 requests a minute per account when its
    # tests run back to back, so that limit is raised; it is read at startup, hence the restart.
    local answer
    answer=$(jmap_admin <<EOF
{"using":["urn:ietf:params:jmap:core","urn:stalwart:jmap"],"methodCalls":[
 ["x:Domain/set",{"create":{"domain":{"name":"barbican.test"}}},"d"],
 ["x:Account/set",{"create":{
   "alice":{"@type":"User","name":"alice","domainId":"#domain","credentials":{"0":{"@type":"Password","secret":"$alice_pw"}}},
   "bob":{"@type":"User","name":"bob","domainId":"#domain","credentials":{"0":{"@type":"Password","secret":"$bob_pw"}}}}},"a"],
 ["x:Http/set",{"update":{"singleton":{"rateLimitAuthenticated":{"count":100000,"period":60000}}}},"h"]]}
EOF
    ) || die "provisioning request failed: $answer"
    case $answer in
        *'"notCreated"'*|*'"notUpdated"'*|*'"error"'*) die "Stalwart refused the fixture: $answer" ;;
    esac
    docker restart "$name" >/dev/null
    wait_ready "$version"
    # New Stalwart 1.2 accounts get Inbox, Drafts, Sent Items, Junk Mail and Deleted Items, but no
    # Archive; the live tests archive mail, as the owner's accounts do.
    local who account
    for who in alice:"$alice_pw" bob:"$bob_pw"; do
        account=$(curl -sf -m 10 -u "${who%%:*}@barbican.test:${who#*:}" "$url/jmap/session" \
            | grep -o '"urn:ietf:params:jmap:mail":"[^"]*"' | head -1 | cut -d'"' -f4) \
            || die "${who%%:*}@barbican.test cannot sign in"
        answer=$(curl -sS --fail-with-body -m 30 -u "${who%%:*}@barbican.test:${who#*:}" \
            -H 'Content-Type: application/json' --data-binary @- "$url/jmap/" <<EOF
{"using":["urn:ietf:params:jmap:core","urn:ietf:params:jmap:mail"],"methodCalls":[
 ["Mailbox/set",{"accountId":"$account","create":{"archive":{"name":"Archive","role":"archive"}}},"m"]]}
EOF
        ) || die "${who%%:*}@barbican.test cannot sign in: $answer"
        case $answer in *'"created"'*) ;; *) die "no Archive for ${who%%:*}: $answer" ;; esac
    done

    # Bob's S/MIME certificate for the encryption-at-rest step of settings_live_review; the test
    # also offers the private key next to it (fixture-key.pem) to see it refused.
    openssl req -x509 -newkey rsa:2048 -nodes -days 2 -sha256 -subj "/CN=Bob/emailAddress=bob@barbican.test" \
        -addext "subjectAltName=email:bob@barbican.test" -addext "keyUsage=digitalSignature,keyEncipherment" \
        -addext "extendedKeyUsage=emailProtection" \
        -keyout "$dir/fixture-key.pem" -out "$dir/fixture-cert.pem" 2>/dev/null || die "openssl could not make the certificate"

    {
        echo "MDMAIL_TEST_STALWART_PORT=$port"
        echo "MDMAIL_SETTINGS_DISPOSABLE=$port"
        echo "MDMAIL_TEST_ALICE_PASSWORD=$alice_pw"
        echo "MDMAIL_TEST_BOB_PASSWORD=$bob_pw"
        echo "MDMAIL_TEST_PUBLIC_CERT=$dir/fixture-cert.pem"
        echo "STALWART_FIXTURE_ADMIN_PASSWORD=$admin_pw"
    } > "$dir/fixture.env"
    if [ -n "${GITHUB_ENV:-}" ]; then
        echo "::add-mask::$admin_pw"; echo "::add-mask::$alice_pw"; echo "::add-mask::$bob_pw"
        cat "$dir/fixture.env" >> "$GITHUB_ENV"
    fi
    echo "Stalwart $version is ready on $url (alice@barbican.test, bob@barbican.test)."
    echo "Test settings: $dir/fixture.env  (set -a; . $dir/fixture.env; set +a)"
}

case $cmd in
    up) up "${2:-}" ;;
    down) down; echo "Removed $name and $dir." ;;
    *) sed -n '2,8p' "$0" >&2; exit 2 ;;
esac
