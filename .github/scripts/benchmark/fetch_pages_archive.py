"""Recover the immutable Graphite observatory before replacing the Pages site."""

import argparse
import hashlib
from http.client import HTTPSConnection
from pathlib import Path


HOST = 'johnsonlee.io'
ARCHIVE_PATH = '/graphite/archive/index.html'
ORIGINAL_PATH = '/graphite/'
ARCHIVE_SHA256 = '07d4ac3202168fef9173fb1c0db014a2c22f512cbfb0be43349b3e3018f55d71'
MAX_BYTES = 1024 * 1024
# Request the original bytes. The edge may inject analytics into HTML responses.
HEADERS = {'Accept': 'application/octet-stream', 'Cache-Control': 'no-transform'}


def fetch(path):
    # No redirect handling. Only the two fixed paths on this host are trusted.
    connection = HTTPSConnection(HOST, timeout=20)
    try:
        connection.request('GET', path, headers=HEADERS)
        with connection.getresponse() as response:
            if response.status == 404 and path == ARCHIVE_PATH:
                return None
            if response.status != 200:
                raise ValueError(f'{path} returned HTTP {response.status}')
            data = response.read(MAX_BYTES + 1)
            if len(data) > MAX_BYTES or hashlib.sha256(data).hexdigest() != ARCHIVE_SHA256:
                raise ValueError(f'{path} does not match the pinned historical report')
            return data
    finally:
        connection.close()


def save_archive(output):
    data = fetch(ARCHIVE_PATH)
    # Only the first deployment has no archive yet. The previous home page
    # must match the very same bytes before it can be moved to /archive/.
    if data is None:
        data = fetch(ORIGINAL_PATH)
    with output.open('xb') as destination:
        destination.write(data)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    save_archive(args.output)
