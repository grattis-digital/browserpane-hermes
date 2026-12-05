import assert from 'node:assert/strict';

type DamageTileCounter = 'classify_current_tiles' | 'classify_previous_tiles' | 'classify_reused_tiles' | 'classify_inactive_tiles';
type DamageCounter = 'capture_seq' | 'damage_rects' | 'damage_area' | 'damage_width' | 'damage_height' | DamageTileCounter;
type DamageDecision = 'readback_choice' | 'damage_reason';
export type DamageAnalysisRow = Record<DamageCounter, number> & Record<DamageDecision, string>;
export type DamageAnalysisReport = { captures: number; choices: Record<string, number>; reasons: Record<string, number>;
  totals: Record<DamageTileCounter, number>; rows: DamageAnalysisRow[]; scope: string };

// Content-free counts. These explain choices, not GPU duration or wire savings.
export class DamageAnalysisDiagnostics {
  static parse(logs: string): DamageAnalysisReport {
    assert.equal(typeof logs, 'string');
    const rows: DamageAnalysisRow[] = [], choices: Record<string, number> = {}, reasons: Record<string, number> = {};
    for (const line of logs.replace(/\x1b\[[0-9;]*m/g, '').split('\n')) {
      if (!line.includes('bpane_capture_timings') || !line.includes('capture timings')) continue;
      // The two loops below assign every key of the row or throw before it is read.
      const row = {} as DamageAnalysisRow;
      for (const key of ['capture_seq', 'damage_rects', 'damage_area', 'damage_width', 'damage_height',
        'classify_current_tiles', 'classify_previous_tiles', 'classify_reused_tiles', 'classify_inactive_tiles'] as const) {
        const match = line.match(new RegExp(`\\b${key}=(\\d+)(?=\\s|$)`));
        assert(match && Number.isSafeInteger(Number(match[1])), 'Invalid/missing analysis metric: ' + key);
        row[key] = Number(match[1]);
      }
      for (const [key, allowed] of [
        ['readback_choice', ['disabled', 'forced', 'no_history', 'unknown_damage', 'invalid_damage', 'broad_damage', 'regional']],
        ['damage_reason', ['unavailable', 'known', 'invalidated', 'empty', 'ack_failed', 'geometry_mismatch']],
      ] satisfies [DamageDecision, string[]][]) {
        const match = line.match(new RegExp(`\\b${key}="?([a-z_]+)"?(?=\\s|$)`));
        // Capture group 1 is mandatory in the pattern, so a match always carries it.
        assert(match && allowed.includes(match[1]!), 'Invalid/missing decision: ' + key);
        row[key] = match[1]!;
      }
      assert(!rows.length || row.capture_seq > rows.at(-1)!.capture_seq, 'Split capture restart/duplicate runs');
      rows.push(row);
      choices[row.readback_choice] = (choices[row.readback_choice] ?? 0) + 1;
      reasons[row.damage_reason] = (reasons[row.damage_reason] ?? 0) + 1;
    }
    assert(rows.length, 'No damage-analysis diagnostics');
    // Filled for every tile counter by the loop below.
    const totals = {} as Record<DamageTileCounter, number>;
    for (const key of ['classify_current_tiles', 'classify_previous_tiles', 'classify_reused_tiles', 'classify_inactive_tiles'] as const) {
      totals[key] = rows.reduce((sum, row) => sum + row[key], 0);
      assert(Number.isSafeInteger(totals[key]));
    }
    return { captures: rows.length, choices, reasons, totals, rows,
      scope: 'Diagnostic decisions and hash work; neither GPU timing nor an input/frame join' };
  }
}
