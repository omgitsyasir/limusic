// Self-check for the Navidrome helpers (`navidrome.ts`), run by `pnpm test`:
//
//     node --experimental-strip-types ui/src/lib/navidrome.check.ts
import {
	clampTolerance,
	formatDuration,
	navidromeSource,
	parseDuration,
	qualityLabel,
	setting,
	songQuality
} from './navidrome.ts';

function ok(cond: boolean, what: string): void {
	if (!cond) throw new Error(`FAIL: ${what}`);
}

const kbps = (n: number) => `${n} kbps`;

ok(parseDuration('3:45') === 225, 'm:ss');
ok(parseDuration('1:02:03') === 3723, 'h:mm:ss');
ok(parseDuration('') === null && parseDuration(undefined) === null, 'missing');
ok(parseDuration('abc') === null && parseDuration('12') === null, 'not a duration');

ok(formatDuration(225) === '3:45', 'formats m:ss');
ok(formatDuration(3723) === '1:02:03', 'formats h:mm:ss');
ok(formatDuration(0) === '' && formatDuration(null) === '', 'unknown is empty');

ok(qualityLabel({ suffix: 'flac', bitRate: 900 }, kbps) === 'FLAC', 'codec first');
ok(qualityLabel({ suffix: null, bitRate: 1411 }, kbps) === '1411 kbps', 'bitrate without a codec');
ok(qualityLabel({}, kbps) === '', 'nothing known');
ok(songQuality({ id: '1', title: 'x', suffix: 'flac', bitRate: 1000 }, kbps) === 'FLAC · 1000 kbps', 'row line');
ok(songQuality({ id: '1', title: 'x' }, kbps) === '', 'row line, nothing known');

ok(navidromeSource({ source: { provider: 'navidrome', suffix: 'flac' } })?.suffix === 'flac', 'navidrome source');
ok(navidromeSource({ source: { provider: 'youtube' } }) === null, 'youtube is not ours');
ok(navidromeSource(null) === null && navidromeSource({}) === null, 'no source');

ok(setting({}, 'navidrome_match_mode') === 'lenient', 'default mode');
ok(setting({ navidrome_scrobble: 'false' }, 'navidrome_scrobble') === 'false', 'stored value wins');
ok(setting({}, 'navidrome_enabled') === 'false', 'off by default');

ok(clampTolerance('7') === 7 && clampTolerance(-3) === 0 && clampTolerance(99) === 60, 'clamped');
ok(clampTolerance('x') === 4, 'garbage falls back to the default');

console.log('ok');
