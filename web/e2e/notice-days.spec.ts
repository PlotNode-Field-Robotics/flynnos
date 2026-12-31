import { dayIn } from '../src/lib/noticeDays';
import { clearHomeZone, setHomeZone } from '../src/lib/zone';
import { expect, test } from './fixtures';

// regression_2022_not_now_uses_home_zone (FT-2022): "Tomorrow" is the day
// after today at home, whatever zone the browser is in.
test('the days of Not now are counted from today in the home zone', () => {
  const noon = new Date('2030-01-01T12:00:00Z');
  try {
    setHomeZone('Pacific/Kiritimati'); // UTC+14: already 2 January there
    expect(dayIn(1, noon)).toBe('2030-01-03');
    setHomeZone('Pacific/Pago_Pago'); // UTC-11: 1 January there
    expect(dayIn(1, noon)).toBe('2030-01-02');
    expect(dayIn(30, noon)).toBe('2030-01-31');
  } finally {
    clearHomeZone();
  }
});
