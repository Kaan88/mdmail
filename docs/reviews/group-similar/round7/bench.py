"""Round 6 reviewer's star benchmark (target/review-120/round6/check.py `load|bench|...`), with the
exe as an argument: act-row star a0-inbox-m0, 1,711 rows loaded, 9 samples, grouping ON / OFF / ON."""
from pathlib import Path
import sys, time, json, statistics
sys.path.insert(0, str(Path('tools/mockshot').resolve()))
from mockshot import App, free_port
exe, name = Path(sys.argv[1]).resolve(), sys.argv[2]
out = Path(__file__).resolve().parent
work = out / 'bench-work' / name
work.mkdir(parents=True, exist_ok=True)
a = App(exe, work, free_port(9300), 'review', '1', private_desktop=True)
log = open(out / f'bench-{name}.txt', 'w', encoding='utf-8')
def note(*m):
    print(*m, file=log, flush=True); print(*m, flush=True)
try:
    s = a.send
    s('resize 1280 800'); s('theme light')
    for _ in range(80):
        if json.loads(s('shell'))['list_similar']: break
        time.sleep(.2)
    for _ in range(40):
        s('scroll-list 200000'); time.sleep(.12)
    s('scroll-list -200000')
    def bench(tag):
        time.sleep(.5)
        h = json.loads(s('shell')); times = []
        for _ in range(9):
            t = time.perf_counter(); ret = s('act-row star a0-inbox-m0')
            times.append(round((time.perf_counter() - t) * 1000, 1)); time.sleep(.14)
        note(tag, ret, h['list_loaded'], len(h['list_similar']), times, 'median ms', statistics.median(times))
    def toggle():
        for c in ('settings open', 'settings tab message_list', 'click 997 239', 'settings close'): s(c)
    bench('ON '); toggle(); bench('OFF'); toggle(); bench('ON ')
finally:
    a.close(); log.close()
