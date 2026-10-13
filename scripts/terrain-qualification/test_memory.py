"""Pure receipt/physical-coverage checks; no GDAL, helper, process or measurement."""
import copy
import json
import unittest

from memory_prepare import case, SPEC
from memory_measure import check_job, worldfile
from measure import record_rss_sample


class MemoryReceiptTests(unittest.TestCase):
    def test_phase_transition_retains_process_peak_without_inventing_settled_peak(self):
        baselines={}
        peak,phase=record_rss_sample(900,'rendering','settled_baseline',100,baselines)
        self.assertEqual((peak,phase),(900,'transition'))
        self.assertEqual(baselines,{})
        peak,phase=record_rss_sample(200,'settled_baseline','settled_baseline',peak,baselines)
        self.assertEqual((peak,phase),(900,'settled_baseline'))
        self.assertEqual(baselines,{'settled_baseline':200})
        peak,phase=record_rss_sample(None,'prepared_baseline','prepared_baseline',peak,baselines)
        self.assertEqual(peak,900)
        self.assertNotIn('prepared_baseline',baselines)

    def test_full_source_extent_and_cell_centres_are_literal_at_all_sizes(self):
        spec=json.loads(SPEC.read_text())
        for size, extent, step in [
            (512, [2595392.,1184640.,2619968.,1200000.], 12.),
            (2048,[2581568.,1138560.,2679872.,1200000.], 48.),
            (4096,[2563136.,1077120.,2759744.,1200000.],96.)]:
            with self.subTest(size=size):
                w=case(spec,size)
                self.assertEqual(w['display_extent'],extent)
                self.assertEqual(w['processing']['resolution_m'],30.)
                self.assertEqual(w['source_cells'],size*size)
                self.assertEqual(worldfile(extent,2048,1280),
                                 [step,0.,0.,-step,extent[0]+step/2,extent[3]-step/2])
                self.assertLess(extent[0],w['source_bounds'][0])
                self.assertGreater(extent[2],w['source_bounds'][2])
                self.assertEqual([extent[1],extent[3]],[w['source_bounds'][1],w['source_bounds'][3]])

    @staticmethod
    def receipt():
        timing={'ledger_limit_bytes':512<<20,'ledger_live_bytes':1024,
                'ledger_high_water_bytes':80<<20,'completed_warps':2,
                'completed_strips':5,'cpu_nodes':12,'metal_nodes':0}
        return {'all_records':[
            {'event':'phase','phase':name,'timings':copy.deepcopy(timing)}
            for name in ('process_baseline','loaded_baseline','prepared_baseline','rendering','settled_baseline')]
            +[{'event':'export','state':'committed','quality':'final','cancelled':False,'timings':timing},
              {'event':'finished','attempts':1,'failures':0}],
            'baseline_sampled_peaks_bytes':{'loaded_baseline':100,'prepared_baseline':200,'settled_baseline':100}}

    def test_resource_refusal_cannot_pass_with_old_complete_work_counters(self):
        result=self.receipt()
        self.assertEqual(check_job(result,512<<20),[])
        attempt=result['all_records'][-2]
        attempt['state']='error'
        attempt['diagnostic']='BudgetExceeded'
        self.assertIn('refusal_or_cancel_is_not_bounded_execution',check_job(result,512<<20))

    def test_increased_budget_and_missing_prepared_state_are_not_complete_evidence(self):
        result=self.receipt()
        result['all_records'][-2]['timings']['ledger_limit_bytes']=2<<30
        result['all_records']=[r for r in result['all_records'] if r.get('phase')!='prepared_baseline']
        problems=check_job(result,512<<20)
        self.assertIn('ordinary_process_budget_changed',problems)
        self.assertIn('missing_phase_prepared_baseline',problems)


if __name__=='__main__': unittest.main()
