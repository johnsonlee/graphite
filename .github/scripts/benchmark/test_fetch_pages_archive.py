"""Offline tests for preservation across the first and subsequent deployments."""

import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import MagicMock, call, patch

import fetch_pages_archive as archive


def response(status, data=b''):
    result = MagicMock()
    result.__enter__.return_value = result
    result.status = status
    result.read.return_value = data
    return result


class PagesArchiveTest(unittest.TestCase):
    data = b'<html>original report</html>'

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.output = Path(directory.name) / 'archive.html'
        connection = patch.object(archive, 'HTTPSConnection')
        self.client = connection.start()
        self.addCleanup(connection.stop)
        self.http = self.client.return_value
        checksum = patch.object(archive, 'ARCHIVE_SHA256', hashlib.sha256(self.data).hexdigest())
        checksum.start()
        self.addCleanup(checksum.stop)

    def test_later_deployment_preserves_archive_without_downloading_the_new_home_page(self):
        page = response(200, self.data)
        self.http.getresponse.return_value = page
        archive.save_archive(self.output)
        self.client.assert_called_once_with('johnsonlee.io', timeout=20)
        self.http.request.assert_called_once_with('GET', '/graphite/archive/index.html', headers=archive.HEADERS)
        self.http.close.assert_called_once()
        page.read.assert_called_once_with(archive.MAX_BYTES + 1)
        self.assertEqual(self.output.read_bytes(), self.data)

    def test_first_deployment_can_recover_the_original_home_page_on_404_only(self):
        self.http.getresponse.side_effect = [response(404, b'custom 404 HTML'), response(200, self.data)]
        archive.save_archive(self.output)
        self.assertEqual(self.http.request.call_args_list, [
            call('GET', '/graphite/archive/index.html', headers=archive.HEADERS),
            call('GET', '/graphite/', headers=archive.HEADERS),
        ])
        self.assertEqual(self.output.read_bytes(), self.data)

    def test_redirect_network_failure_or_changed_archive_never_falls_back(self):
        for invalid in [response(301), response(500), TimeoutError(), response(200, b'new report')]:
            with self.subTest(invalid=invalid):
                self.http.reset_mock()
                self.http.getresponse.side_effect = [invalid, response(200, self.data)]
                with self.assertRaises((ValueError, TimeoutError)):
                    archive.save_archive(self.output)
                self.http.request.assert_called_once_with('GET', '/graphite/archive/index.html', headers=archive.HEADERS)
                self.http.close.assert_called_once()
                self.assertFalse(self.output.exists())

    def test_unverified_or_missing_home_page_also_blocks_publication(self):
        for invalid in [response(404), response(200, b'new report'), response(302)]:
            with self.subTest(invalid=invalid):
                self.http.getresponse.side_effect = [response(404), invalid]
                with self.assertRaises(ValueError):
                    archive.save_archive(self.output)
                self.assertFalse(self.output.exists())
