"""Independent small-data reference calculations, not an execution of Flux."""
from itertools import accumulate, islice, count
from functools import reduce
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "benchmarks/workloads/composite/expected"

def seq(xs):
    return '[' + ' '.join(map(str, xs)) + ']'

def tup(*xs):
    return '(' + ', '.join(map(str, xs)) + ')'

def verify(name, lines):
    expected = (ROOT / f'{name}.stdout').read_text()
    actual = '\n'.join(lines) + '\n'
    assert expected == actual, (name, expected, actual)
    print(name + ': reference output agrees')

x = [(1, 2), (3, 4), (5, 6)]
w = [1, 2]
actual = [5, 8, 12]
pred = [sum(a*b for a,b in zip(row,w)) for row in x]
cols = [sum(col) for col in zip(*x)]
err = [p-a for p,a in zip(pred,actual)]
squares = [e*e for e in err]
exceptions = [s for s in squares if s>1]
verify('mathematics', [tup(seq([len(x),1]),seq(pred)),tup(seq(cols),seq(err)),tup(sum(squares),sum(exceptions),len(exceptions))])

ledger = [(1,800,780),(2,500,540),(1,300,300),(2,500,490),(3,900,900)]
accounts = {2:'silver',1:'gold'}
joined = sorted([(accounts[i],d,p) for i,d,p in ledger if i in accounts],key=lambda x:x[1])
names,due,paid = map(list,zip(*joined))
v = [d-p for d,p in zip(due,paid)]
exceptions = [x for x in v if x]
original = dict(gross=0, receipts=0, net=0, count=0)
summary = dict(original, gross=sum(due),receipts=sum(paid),net=sum(v),count=len(exceptions))
verify('reconciliation',[tup(seq(names),seq(due),seq(paid)),tup(seq(v),seq(exceptions),seq(accumulate(v))),tup(*summary.values()),tup(original['gross'],original['net'],len(ledger),len(joined))])

source = [i*i for i in range(1,11) if i>1 and i*i<70]
windows = [sum(source[i:i+3]) for i in range(len(source)-2)]
prefix = windows[:3]
verify('streaming',[seq(prefix),seq(accumulate(prefix)),seq(prefix),seq([]),seq([])])

trace = ['constructed']
def plan():
    trace.extend(['invoice','adjustment'])
    v=800-20
    trace.extend([str(v),'fee'])
    v-=5
    trace.append(str(v))
    return v
v = plan(); trace.append(str(v)); trace.append(str(plan()))
optional = lambda x: f'?1 {x*x}' if x>0 else '?0'
trace.extend([tup(optional(v),optional(0),optional(-1)),'rejected','0b'])
verify('settlement',trace)

spread = lambda a,b:a-b
verify('symbolic-control',[tup('?1 '+str(reduce(spread,[10,3,2])),'?1 '+str(reduce(spread,[20,4,1])),spread(20,10),spread(4,1))])
def bad():
    raise ZeroDivisionError('invalid branch demanded')
def plan_stream():
    yield from count(8)
    yield bad()
def bad_stream():
    yield bad()
verify('demand-control',['constructed',seq(islice(plan_stream(),3)),seq(islice(plan_stream(),2)),seq(islice(bad_stream(),0))])
try:
    list(islice(bad_stream(),1))
except ZeroDivisionError:
    print('composite-demand-control: reference negative demand fails')
else:
    raise AssertionError('bad branch unexpectedly completed')

# Aligned pairing must produce the same exact finance result as explicit zip.
actual, budget, rates = (120, 90, 170), (100, 100, 160), (2, 3, 4)
variance = [a-b for a, b in zip(actual, budget)]
weighted = [v*r for v, r in zip(variance, rates)]
verify('aligned-reconciliation', [tup(seq(variance), seq(weighted), sum(weighted))])
