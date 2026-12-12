#!/usr/bin/env bash
set -euo pipefail

# Ubuntu 24.04 restricts user namespaces. Grant only the packaged bwrap binary
# on a disposable GitHub VM. Never change a self-hosted runner's policy.
if [[ ${RUNNER_ENVIRONMENT:-} == github-hosted ]] && ! bwrap --dev-bind / / -- /bin/true; then
    sudo apparmor_parser -a <<'PROFILE'
abi <abi/4.0>,
profile sluice-ci-bwrap /usr/bin/bwrap flags=(unconfined) {
    userns,
}
PROFILE
fi

bwrap --dev-bind / / -- bwrap --dev-bind / / -- /bin/true
