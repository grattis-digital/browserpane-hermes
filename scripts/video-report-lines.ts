import assert from 'node:assert/strict';

/** The numbers of one `viewer video:` or `page video:` log line, by key. */
export type VideoLine = Readonly<Record<string, number>>;

// The diagnostic lines BPANE_VIDEO_STATS=1 adds for a viewer's own video counters (gateway) and for the page's video
// element (host). A line is accepted only in its exact shape: every key in order, every value a plain number.
export class VideoReportLines {
  static readonly VIEWER_KEYS = ['client', 'reason', 'ms', 'gatewayMs', 'queued', 'refused', 'reliable', 'wire', 'lostPackets',
    'congestionEvents', 'rttMs', 'cwnd', 'datagrams', 'datagramBytes', 'units', 'incomplete', 'duplicates', 'beforeKeyframe',
    'late', 'lost', 'backlog', 'decodeErrors', 'submitted', 'decoded', 'committed', 'superseded', 'rejected', 'overlayClears',
    'maxCommitGapMs', 'commitGaps55', 'commitGaps105', 'maxArrivalGapMs', 'arrivalGaps55', 'arrivalGaps105', 'maxDecodeMs'] as const;
  static readonly PAGE_KEYS = ['samples', 'frames', 'dropped', 'presented', 'mediaMs', 'playMs'] as const;

  /** Lines of a container log that carry `prefix`, without colour codes and without what precedes the prefix. */
  static find(log: string, prefix: 'viewer video: ' | 'page video: '): string[] {
    return log.split('\n').map(line => line.replace(/\u001b\[[0-9;]*m/g, '')).filter(line => line.includes(prefix))
      .map(line => line.slice(line.indexOf(prefix)).trimEnd());
  }

  /** `reason` is returned as 1 for `hidden` and 0 for `interval`. */
  static viewer(line: string): VideoLine {
    return VideoReportLines.parse(line, 'viewer video: ', VideoReportLines.VIEWER_KEYS,
      (key, value) => key === 'reason' ? ({ interval: 0, hidden: 1 } as Record<string, number>)[value] : undefined);
  }

  /** `presented` is -1 when the page's browser did not report it (`na`). */
  static page(line: string): VideoLine {
    return VideoReportLines.parse(line, 'page video: ', VideoReportLines.PAGE_KEYS,
      (key, value) => key === 'presented' && value === 'na' ? -1 : undefined);
  }

  private static parse(line: string, prefix: string, keys: readonly string[],
    named: (key: string, value: string) => number | undefined): VideoLine {
    assert(line.startsWith(prefix), 'Not a video line: ' + line.slice(0, 40));
    const fields = line.slice(prefix.length).split(' ');
    assert.deepEqual(fields.map(field => field.split('=')[0]), keys, 'Unexpected keys in: ' + line);
    return Object.fromEntries(fields.map(field => {
      const [key, value, ...rest] = field.split('=');
      assert(key !== undefined && value !== undefined && rest.length === 0, 'Malformed field: ' + field);
      const number = named(key, value) ?? (/^\d{1,20}$/.test(value) ? Number(value) : Number.NaN);
      assert(Number.isFinite(number), `Not a number: ${field}`);
      return [key, number];
    }));
  }
}
