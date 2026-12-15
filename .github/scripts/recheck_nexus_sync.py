"""Run the same offline check before and after a proposed repair, outside the checkout."""

import argparse
from pathlib import Path
import subprocess
import tempfile

from nexus_sync import SHA, Manual, changes, git


def isolated(tree, command, directory):
    archive = Path(directory, 'source.tar')
    git('archive', '--format=tar', f'--output={archive}', tree)
    toolchain = Path(subprocess.check_output(['rustup', 'which', 'rustc'], text=True).strip()).parents[1]
    # Unpack inside the sandbox. Never mount the checkout, user home, sockets or package caches.
    args = ['bwrap', '--unshare-all', '--unshare-net', '--die-with-parent', '--new-session', '--clearenv',
            '--unshare-user', '--cap-drop', 'ALL', '--disable-userns',
            '--ro-bind', '/usr', '/usr', '--symlink', 'usr/bin', '/bin', '--symlink', 'usr/lib', '/lib',
            '--symlink', 'usr/lib64', '/lib64', '--ro-bind', str(toolchain), '/rust',
            '--ro-bind', str(archive), '/source.tar', '--dev', '/dev', '--proc', '/proc',
            '--size', '536870912', '--tmpfs', '/tmp', '--chdir', '/tmp', '--setenv', 'HOME', '/tmp',
            '--setenv', 'PATH', '/rust/bin:/usr/bin', '--setenv', 'CARGO_NET_OFFLINE', 'true',
            '/bin/sh', '-ec', 'tar xf /source.tar; echo READY; exec prlimit --fsize=16777216 --nproc=128 -- "$@"',
            'check', *command]
    with tempfile.TemporaryFile(dir=directory) as log:
        result = subprocess.run(args, timeout=120, stdin=subprocess.DEVNULL, stdout=log,
                                stderr=subprocess.STDOUT, env={'PATH': '/usr/bin:/bin'})
        log.seek(0)
        if log.readline(128) != b'READY\n' or result.returncode not in (0, 1, 101):
            raise Manual('Sandbox or command unavailable. Do not retry outside isolation.')
        print(tree, result.returncode, repr(log.read(2048)))
        return result.returncode


def recheck(head, patch, command):
    if not SHA.fullmatch(head) or not command:
        raise Manual('Supply an exact head and a trusted offline check.')
    with tempfile.TemporaryDirectory() as directory:
        index = {'GIT_INDEX_FILE': f'{directory}/index'}
        git('read-tree', head, **index)
        git('apply', '--cached', '--whitespace=error', '-', data=patch, **index)
        repaired = git('write-tree', **index)
        files = set(changes(head, repaired))
        batch = git('diff', '--name-only', '--no-renames', '-z', head + '^', head).split('\0')
        if not files or not files.issubset(batch):
            raise Manual('Limit repairs to affected, eligible paths.')
        if isolated(head, command, directory) == 0:
            raise Manual('Failure not reproduced. Do not propose a repair.')
        if isolated(repaired, command, directory) != 0:
            raise Manual('Check failed after repair. Stop for manual investigation.')
        return repaired


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('head')
    parser.add_argument('patch', type=Path)
    parser.add_argument('command', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    print('Local check only:', recheck(args.head, args.patch.read_text(), args.command))
