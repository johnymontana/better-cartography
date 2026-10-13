"""Pure adversarial receipt tests; no GPU, process, fixture or timing execution."""
import copy
import unittest
from preview import reduce


class PreviewReceiptTests(unittest.TestCase):
    def case(self):
        spec = {'layer': 'terrain', 'width': 2048, 'height': 1280, 'altitudes': list(range(45, 56))}
        records = [{'event': 'metal', 'name': 'test-only', 'registry_id': 1}]
        for n in range(11):
            request = f'channel:{n}'
            image = {'layer_id': 'terrain', 'origin_request_id': request, 'current_request_id': request,
                     'image_identity': n+1, 'current_request_image': True, 'stage': 'ready',
                     'requested_quality': 'final', 'image_quality': 'final', 'width': 2048, 'height': 1280,
                     'cpu_nodes': 2, 'metal_nodes': 0, 'request_age_ns': 100, 'queue_ns': 1, 'prepare_ns': 2,
                     'worker_ns': 3, 'timings': dict(saturated=False, **{key: 0 for key in
                         ('source_ns', 'crop_ns', 'node_wall_ns', 'cpu_ns', 'upload_ns', 'gpu_ns', 'readback_ns', 'warp_ns')})}
            records.append({'event': 'preview', 'index': n, 'kind': 'cold' if n == 0 else 'warm',
                            'attempted': True, 'altitude_deg': 45+n, 'state': 'gpu_complete',
                            'endpoint': 'gpu_complete_canvas_texture', 'command_buffer_completed': True,
                            'completion_marker': 'one_pixel_blit', 'marker_bgra': [255, 255, 255, 255],
                            'origin_request_id': request, 'image_identity': n+1, 'elapsed_seconds': 1.8,
                            'scene_query_total_ns': 1, 'render_submit_total_ns': 2,
                            'request_to_gpu_lower_seconds': 1.7, 'request_to_gpu_upper_seconds': 1.9,
                            'last_report': {'stale': False, 'target_width': 2048, 'target_height': 1280,
                                            'ledger_limit_bytes': 512 << 20, 'ledger_live_bytes': 50,
                                            'ledger_high_water_bytes': 80, 'images': [image]}})
        records.append({'event': 'finished', 'attempts': 11, 'failures': 0})
        return spec, {'exit': 0, 'timeout': False, 'time_maximum_rss_bytes': 1000, 'all_records': records}

    def test_uses_larger_inclusive_bound_and_retains_slow_sample(self):
        spec, result = self.case()
        self.assertEqual(reduce(result, spec, 2 << 30)['target_status'], 'PASS')
        result['all_records'][6]['elapsed_seconds'] = 2.01
        report = reduce(result, spec, 2 << 30)
        self.assertTrue(report['complete'])
        self.assertEqual(report['target_status'], 'UNMET')
        self.assertEqual(report['warm_conservative']['p95_seconds'], 2.01)
        self.assertEqual(len(report['outcomes']), 11)

    def test_missing_failed_duplicate_and_wrong_shape_cannot_make_smaller_passing_set(self):
        spec, original = self.case()
        variants = []
        absent = copy.deepcopy(original); absent['all_records'].pop(5); variants.append(absent)
        failed = copy.deepcopy(original); failed['all_records'][4]['state'] = 'error'; variants.append(failed)
        duplicate = copy.deepcopy(original); duplicate['all_records'].insert(5, copy.deepcopy(duplicate['all_records'][4])); variants.append(duplicate)
        malformed = copy.deepcopy(original); malformed['all_records'] = {'not': 'a list'}; variants.append(malformed)
        for result in variants:
            report = reduce(result, spec, 2 << 30)
            self.assertFalse(report['complete'])
            self.assertEqual(report['target_status'], 'UNMET')
            self.assertEqual(len(report['outcomes']), 11)

    def test_ready_status_and_scaled_or_old_image_are_not_gpu_complete_canvas(self):
        spec, original = self.case()
        for target, key, value in [('row', 'command_buffer_completed', False), ('row', 'endpoint', 'presented'),
                                   ('report', 'stale', True), ('image', 'width', 512),
                                   ('image', 'current_request_image', False), ('image', 'image_quality', 'preview'),
                                   ('row', 'render_submit_total_ns', None), ('image', 'timings', {'saturated': False})]:
            result = copy.deepcopy(original); item = result['all_records'][2]
            where = item if target == 'row' else item['last_report'] if target == 'report' else item['last_report']['images'][0]
            where[key] = value
            self.assertEqual(reduce(result, spec, 2 << 30)['target_status'], 'UNMET')

    def test_same_request_or_image_and_increased_budget_are_refused(self):
        spec, original = self.case()
        for change in ('request', 'image', 'budget'):
            result = copy.deepcopy(original); item = result['all_records'][2]; image = item['last_report']['images'][0]
            if change == 'request':
                item['origin_request_id'] = image['origin_request_id'] = image['current_request_id'] = 'channel:0'
            elif change == 'image': item['image_identity'] = image['image_identity'] = 1
            else: item['last_report']['ledger_limit_bytes'] = 2 << 30
            self.assertEqual(reduce(result, spec, 2 << 30)['target_status'], 'UNMET')


if __name__ == '__main__': unittest.main()
