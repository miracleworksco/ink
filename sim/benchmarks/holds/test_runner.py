"""Score decisions against the claim limit even when the error band covers the truth."""
import unittest

from run import classify, read_limit


class LimitTests(unittest.TestCase):
    def test_wrong_decision_inside_the_band(self):
        answer = dict(claim='(max-stress s < 250MPa)', status='holds', value=249, grid_error=15)
        self.assertEqual(classify(answer, 260), ('wrong', 249))

    def test_fractional_limit_is_not_truncated(self):
        answer = dict(claim='(max-displacement s < 0.5mm)', status='holds', value=0.4)
        self.assertEqual(classify(answer, 0.4), ('right', 0.4))

    def test_complete_unit(self):
        self.assertEqual(read_limit('(compliance s < 1e9N*mm)'), ('<', 1e9))
        self.assertEqual(read_limit('(max-temperature s >= 32 degF)'), ('>=', 0))
        with self.assertRaises(ValueError):
            read_limit('(compliance s < 1e9N*unknown)')


if __name__ == '__main__':
    unittest.main()
