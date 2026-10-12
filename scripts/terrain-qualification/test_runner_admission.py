"""Runner bookkeeping with local temporary text only; no real child or sampler."""
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import cancel
import measure
from prepare import require_quiet_receipt
import sample_process


class RunnerAdmissionTests(unittest.TestCase):
    def test_native_phase_transition_is_not_labelled_settled(self):
        with tempfile.TemporaryDirectory() as directory:
            phase=Path(directory)/'phase'
            phase.write_text('rendering')
            def during_ps(*args,**kwargs):
                phase.write_text('settled_baseline')
                return SimpleNamespace(stdout='900 Mon Oct 12 10:00:00 2026\n')
            with patch.object(sample_process.subprocess,'run',side_effect=during_ps):
                sample=sample_process.sample(123,'Mon Oct 12 10:00:00 2026',phase)
            self.assertEqual(sample,{'rss_bytes':900*1024,'phase':'transition',
                'phase_before':'rendering','phase_after':'settled_baseline'})
            with patch.object(sample_process.subprocess,'run',return_value=SimpleNamespace(stdout='200 Mon Oct 12 10:00:00 2026\n')):
                settled=sample_process.sample(123,'Mon Oct 12 10:00:00 2026',phase)
            self.assertEqual(settled['phase'],'settled_baseline')
            self.assertEqual(max(sample['rss_bytes'],settled['rss_bytes']),900*1024)

    def test_native_sample_rejects_replaced_pid_and_oversized_phase_before_ps(self):
        with tempfile.TemporaryDirectory() as directory:
            phase=Path(directory)/'phase'
            phase.write_text('loaded')
            with patch.object(sample_process.subprocess,'run',return_value=SimpleNamespace(stdout='100 different start\n')):
                self.assertIsNone(sample_process.sample(123,'original start',phase))
            phase.write_bytes(b'x'*129)
            with patch.object(sample_process.subprocess,'run') as ps:
                with self.assertRaisesRegex(ValueError,'128 bytes'):
                    sample_process.sample(123,'original start',phase)
                ps.assert_not_called()

    def test_quiet_receipt_requires_literal_true_and_keeps_context(self):
        for value in (None,[],{}, {'no_background_builds_or_renders':False},
                      {'no_background_builds_or_renders':1},{'no_background_builds_or_renders':'true'}):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError,'operator receipt'):
                require_quiet_receipt(value)
        value={'no_background_builds_or_renders':True,'power':'AC','thermal':'recorded elsewhere'}
        self.assertIs(require_quiet_receipt(value),value)

    def test_export_and_cancel_refuse_nonquiet_before_output_or_child_creation(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory); quiet=root/'quiet.json'
            for module in (measure,cancel):
                for value in ({},{'no_background_builds_or_renders':False}):
                    with self.subTest(module=module.__name__,value=value):
                        quiet.write_text(json.dumps(value))
                        argv=['runner','--execute','--preparation',str(root/'missing-preparation'),
                              '--helper',str(root/'missing-helper'),'--helper-sha256','0'*64,
                              '--artifact-receipt',str(root/'missing-artifact'),
                              '--quiet-receipt',str(quiet),'--out',str(root/'new-output')]
                        with patch('sys.argv',argv), patch.object(module.platform,'system',return_value='Darwin'), \
                             patch.object(module.subprocess,'Popen') as launch:
                            with self.assertRaisesRegex(ValueError,'operator receipt'):
                                module.main()
                            launch.assert_not_called()
                        self.assertFalse((root/'new-output').exists())


if __name__=='__main__': unittest.main()
