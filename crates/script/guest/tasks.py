"""Follows a script that does several things at once.

Python for WebAssembly has no threads. Here each thread of the script is a
task, and one runs until it waits: for a time, for another thread, for an
event or for a lock. Then the next one that can go on does. The clock moves
only when all of them wait, so a test gives the same result each time.

A Python function can't be left in the middle and taken up later, but a
generator can. So each function of the script gets a second form, in which
every call may pause. The first form stays for libraries that call the script.
`start.py` runs this file and gives it the clock.
"""

import __future__

import ast
import builtins
import collections
import concurrent.futures
import functools
import itertools
import queue
import sys
import threading
import traceback
import types

NAME = "strategy.py"
GENERATOR = 0x20
BUSY = {"Thread", "Timer", "ThreadPoolExecutor", "subscribe_ltp", "subscribe_quote", "subscribe_orders"}


def is_busy(tree):
    """Whether the script does more than one thing at a time."""
    return any(
        (isinstance(node, ast.Attribute) and node.attr in BUSY)
        or (isinstance(node, ast.Name) and node.id in BUSY)
        or (isinstance(node, ast.alias) and node.name in BUSY)
        for node in ast.walk(tree)
    )


# --- The second form of each function ---------------------------------------


def own(node):
    """The parts of a function or module that are not in a function inside it."""
    for child in ast.iter_child_nodes(node):
        yield child
        if not isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef, ast.Lambda)):
            yield from own(child)


def bound(tree):
    """The names that a module gives a value."""
    names = set()
    for node in own(tree):
        match node:
            case ast.Name(id=name, ctx=ast.Store() | ast.Del()):
                names.add(name)
            case ast.FunctionDef() | ast.AsyncFunctionDef() | ast.ClassDef():
                names.add(node.name)
            case ast.alias():
                names.add((node.asname or node.name).partition(".")[0])
            case ast.ExceptHandler(name=str(name)) | ast.MatchAs(name=str(name)) | ast.MatchStar(name=str(name)):
                names.add(name)
            case ast.MatchMapping(rest=str(name)):
                names.add(name)
    return names - {"*"}


class Pausing(ast.NodeTransformer):
    """Lets every call of a function pause."""

    def __init__(self, tree):
        given = {node.id for node in ast.walk(tree) if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Store)}
        given |= {node.name for node in ast.walk(tree) if isinstance(node, (ast.FunctionDef, ast.ClassDef))}
        # These never wait, and some look at the function that calls them.
        self.plain = set(dir(builtins)) - given - bound(tree)

    def visit_Call(self, node):
        self.generic_visit(node)
        if isinstance(node.func, ast.Name) and node.func.id in self.plain:
            return node
        call = ast.Call(ast.Name("_flint_go", ast.Load()), [node.func, *node.args], node.keywords)
        return ast.fix_missing_locations(ast.copy_location(ast.YieldFrom(ast.copy_location(call, node)), node))

    def visit_With(self, node):
        self.generic_visit(node)
        for item in node.items:
            value = item.context_expr
            call = ast.copy_location(ast.Call(ast.Name("_flint_enter", ast.Load()), [value], []), value)
            item.context_expr = ast.fix_missing_locations(ast.copy_location(ast.YieldFrom(call), value))
        return node

    def leave(self, node):
        return node

    visit_Lambda = visit_ListComp = visit_SetComp = visit_DictComp = visit_GeneratorExp = leave
    visit_AsyncFunctionDef = visit_TypeAlias = leave

    def visit_AnnAssign(self, node):
        node.value = node.value and self.visit(node.value)
        return node

    def visit_ClassDef(self, node):
        kinds = (ast.FunctionDef, ast.ClassDef)
        node.body = [self.visit(part) if isinstance(part, kinds) else part for part in node.body]
        return node

    def visit_FunctionDef(self, node):
        if any(isinstance(part, (ast.Yield, ast.YieldFrom)) for part in own(node)):
            return node
        node.body = [self.visit(part) for part in node.body]
        # Makes it a generator even when it calls nothing.
        never = ast.parse("if False: yield").body[0]
        for part in ast.walk(never):
            ast.copy_location(part, node.body[0])
        node.body.append(never)
        return node


class Stars(ast.NodeTransformer):
    """`from x import *` is not allowed in a function."""

    def visit_ImportFrom(self, node):
        if node.names[0].name != "*":
            return node
        call = ast.Call(ast.Name("_flint_star", ast.Load()), [ast.Constant(node.module)], [])
        return ast.fix_missing_locations(ast.copy_location(ast.Expr(call), node))


def key(code):
    return code.co_name, code.co_firstlineno


def codes(code):
    """Every function and class of the script, also those inside another."""
    for part in code.co_consts:
        if isinstance(part, types.CodeType):
            if not part.co_name.startswith("<") and part.co_name != "__annotate__":
                yield part
            yield from codes(part)


def both_forms(script):
    """The script as a generator function, and the second form of each of its
    functions by name and line."""
    flags = 0
    tree = ast.parse(script, NAME)
    for node in list(tree.body):
        if isinstance(node, ast.ImportFrom) and node.module == "__future__":
            for name in node.names:
                flags |= getattr(__future__, name.name).compiler_flag
            tree.body.remove(node)

    def made(tree):
        return compile(tree, NAME, "exec", flags=flags, dont_inherit=True)

    found = collections.Counter()
    first = {}
    for code in codes(made(tree)):
        first[key(code)] = code
        found[key(code)] += 1

    def with_first(code):
        """What a second form defines are first forms."""
        parts = (first.get(key(part), part) if isinstance(part, types.CodeType) else part for part in code.co_consts)
        return code.replace(co_consts=tuple(parts))

    names = bound(tree)
    tree = Stars().visit(Pausing(tree).visit(tree))
    body = []
    for node in tree.body:
        if isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
            if node.value is None:
                continue
            node = ast.copy_location(ast.Assign([node.target], node.value), node)
        body.append(node)

    class Plain(ast.NodeTransformer):
        """A name of the module can be neither declared twice nor annotated."""

        def visit_Global(self, node):
            return ast.copy_location(ast.Pass(), node)

        def visit_AnnAssign(self, node):
            if not isinstance(node.target, ast.Name):
                return node
            if node.value is None:
                return ast.copy_location(ast.Pass(), node)
            return ast.copy_location(ast.Assign([node.target], node.value), node)

        def leave(self, node):
            return node

        visit_FunctionDef = visit_AsyncFunctionDef = visit_ClassDef = visit_Lambda = leave

    whole = ast.parse("def _flint_main():\n    if False: yield")
    main = whole.body[0]
    declared = [ast.Global(sorted(names))] if names else []
    main.body = [*declared, *(Plain().visit(node) for node in body), *main.body]
    ast.fix_missing_locations(whole)

    second = {}
    start = None
    for code in codes(made(whole)):
        if code.co_name == "_flint_main":
            start = with_first(code)
        elif code.co_flags & GENERATOR and found[key(code)] == 1 and not first[key(code)].co_flags & GENERATOR:
            if code.co_freevars == first[key(code)].co_freevars:
                second[key(code)] = with_first(code)
    return start, second


# --- Tasks -------------------------------------------------------------------


class Wait:
    """Until a time, in milliseconds, or until something is ready."""

    __slots__ = ("until", "ready")

    def __init__(self, until=None, ready=None):
        self.until, self.ready = until, ready

    def is_over(self, now):
        return (self.until is not None and self.until <= now) or (self.ready is not None and self.ready())


class Done:
    """What a call gave that did not have to wait."""

    __slots__ = ("value",)

    def __init__(self, value):
        self.value = value

    def __iter__(self):
        return self

    def __next__(self):
        raise StopIteration(self.value)


class Task:
    def __init__(self, steps, thread):
        self.steps, self.thread = steps, thread
        self.want = None
        self.is_over = self.failed = False
        # Where it slept since there was something new.
        self.news, self.slept = None, collections.Counter()


class Tasks:
    """Runs the tasks of one script.

    `world` has the clock `now()`, the time of the next price `then()`, a
    counter `news()` that grows with each price and order, `go_to(time)`,
    `next_price()`, `stop(why)` and `leave(code)`.
    """

    def __init__(self, world):
        self.world = world
        self.second = {}
        self.pauses = {}
        self.all = []
        self.task = None
        self.held = []
        self.told = collections.deque()
        self.feed = None

    # Calls

    def go(self, call, /, *args, **options):
        kind = type(call)
        if kind is types.MethodType:
            args = (call.__self__, *args)
            call = call.__func__
            kind = type(call)
        if kind is types.FunctionType:
            code = call.__code__
            if code.co_filename == NAME:
                second = self.second.get((code.co_name, code.co_firstlineno))
                if second is not None:
                    form = types.FunctionType(
                        second, call.__globals__, call.__name__, call.__defaults__, call.__closure__
                    )
                    form.__kwdefaults__ = call.__kwdefaults__
                    return form(*args, **options)
            elif call in self.pauses:
                return self.pauses[call](*args, **options)
        elif kind is functools.partial:
            return self.go(call.func, *call.args, *args, **{**call.keywords, **options})
        elif kind is type and call.__new__ is object.__new__ and self.has_second(call.__init__):
            return self.make(call, args, options)
        elif hasattr(kind, "__call__") and self.has_second(kind.__call__):  # noqa: B004
            return self.go(kind.__call__, call, *args, **options)
        return Done(call(*args, **options))

    def has_second(self, call):
        code = getattr(call, "__code__", None)
        return code is not None and code.co_filename == NAME and key(code) in self.second

    def make(self, kind, args, options):
        new = object.__new__(kind)
        yield from self.go(kind.__init__, new, *args, **options)
        return new

    def enter(self, held):
        """`with` a lock may wait for it."""
        return self.taken(held) if isinstance(held, Lock) else Done(held)

    @staticmethod
    def taken(lock):
        yield from tasks.pauses[type(lock).acquire](lock)
        return Taken(lock)

    def finish(self, steps):
        """Ends a call that a library made, or the first form of a function."""
        while True:
            try:
                want = next(steps)
            except StopIteration as end:
                return end.value
            task = self.task
            if task is None:
                self.world.stop("The script waits before it has begun.")
            task.want = want
            self.held.append(task)
            self.run(task)
            self.held.pop()
            self.task = task

    # One after another

    def add(self, steps, thread):
        self.all.append(Task(steps, thread))
        return self.all[-1]

    def can_go_on(self, task):
        return task.want is None or task.want.is_over(self.world.now())

    def resume(self, task):
        self.task = task
        try:
            task.want = next(task.steps)
            return
        except (StopIteration, SystemExit) as end:
            task.failed = isinstance(end, SystemExit) and end.code not in (None, 0)
        except ModuleNotFoundError as error:
            self.world.missing(error)
        except BaseException as error:
            task.failed = True
            if task is not self.all[0]:
                print(f"Exception in thread {task.thread.name}:", file=sys.stderr)
            traceback.print_exception(error)
        finally:
            self.task = None
        task.is_over = True

    def run(self, until=None):
        main = next(task for task in self.all if task is not self.feed)
        while True:
            moved = False
            for task in list(self.all):
                if until is not None and self.can_go_on(until):
                    return
                if task.is_over or task in self.held or not self.can_go_on(task):
                    continue
                self.resume(task)
                moved = True
            self.all = [task for task in self.all if task is main or not task.is_over]
            if until is not None and self.can_go_on(until):
                return
            if any(self.can_go_on(task) for task in self.held[:-1]):
                self.world.stop(
                    "The script waits in two places at once in a way that a test can't follow:"
                    " inside a list, a lambda or a call from a library."
                )
            if main.is_over and all(task.thread.daemon for task in self.all if task is not main):
                self.world.leave(1 if main.failed else 0)
            if not moved:
                self.wait()

    def wait(self):
        times = [task.want.until for task in self.all if not task.is_over and task.want.until is not None]
        soonest = min(times, default=None)
        if soonest is None or soonest >= self.world.then():
            self.world.next_price()
        else:
            self.world.go_to(soonest)

    def tell(self, call, what):
        """Calls the script with something new, as its price stream would."""
        if self.feed is None:
            self.feed = Task(self.telling(), types.SimpleNamespace(name="prices", daemon=True))
            self.all.insert(0, self.feed)
        self.told.append((call, what))

    def telling(self):
        while True:
            yield Wait(ready=lambda: bool(self.told))
            call, what = self.told.popleft()
            try:
                yield from self.go(call, what)
            except Exception as error:
                # The feed of the real package says it and goes on.
                traceback.print_exception(error)

    def begin(self, script, module):
        start, self.second = both_forms(script)
        names = module.__dict__
        names |= {"__builtins__": builtins, "_flint_go": self.go, "_flint_enter": self.enter}

        def star(name):
            found = __import__(name, fromlist=["*"])
            every = getattr(found, "__all__", [name for name in vars(found) if not name.startswith("_")])
            names.update({name: getattr(found, name) for name in every})

        names["_flint_star"] = star
        main.task = self.add(types.FunctionType(start, names)(), main)
        self.run()


tasks = None


def pausing(steps):
    """A function that may wait, for the script and for libraries."""

    @functools.wraps(steps)
    def call(*args, **options):
        return tasks.finish(steps(*args, **options))

    WAITING[call] = steps
    return call


WAITING = {}


def place():
    """The line of the script that waits."""
    frame = sys._getframe(2)
    while frame is not None and frame.f_code.co_filename != NAME:
        frame = frame.f_back
    return frame and (frame.f_code, frame.f_lineno)


def pause(seconds=None, ready=None):
    """Waits for a time at most, or until `ready`. Whether it was ready."""
    world, task = tasks.world, tasks.task
    if ready is not None and ready():
        return True
    until = None
    if seconds is not None:
        until = world.now() + max(float(seconds), 0) * 1000
        # A task that waited here a few times, with no price and no order
        # since, hardly finds anything new before the next price.
        if task.news != world.news():
            task.news, task.slept = world.news(), collections.Counter()
        here = place()
        if task.slept[here] >= 5:
            until = max(until, world.then())
        task.slept[here] += 1
    yield Wait(until, ready)
    return ready is not None and ready()


@pausing
def sleep(seconds):
    if float(seconds) < 0:
        raise ValueError("sleep length must be non-negative")
    yield from pause(seconds)


# --- Stand-ins for `threading` -----------------------------------------------


class Thread:
    numbers = itertools.count(1)

    def __init__(self, group=None, target=None, name=None, args=(), kwargs=None, *, daemon=None, context=None):
        self._number = next(Thread.numbers)
        self._target, self._args, self._kwargs = target, args, kwargs or {}
        self.name = name or f"Thread-{self._number}"
        self.daemon = current_thread().daemon if daemon is None else daemon
        self.task = None

    def start(self):
        if self.task is not None:
            raise RuntimeError("threads can only be started once")

        def steps():
            return (yield from tasks.go(self.run))

        self.task = tasks.add(steps(), self)

    @pausing
    def run(self):
        if self._target is not None:
            yield from tasks.go(self._target, *self._args, **self._kwargs)

    def is_alive(self):
        return self.task is not None and not self.task.is_over

    @pausing
    def join(self, timeout=None):
        if self.task is None:
            raise RuntimeError("cannot join thread before it is started")
        yield from pause(timeout, lambda: self.task.is_over)

    @property
    def ident(self):
        return None if self.task is None else self._number

    native_id = ident

    def setDaemon(self, daemon):
        self.daemon = daemon

    def isDaemon(self):
        return self.daemon

    def getName(self):
        return self.name

    def setName(self, name):
        self.name = name


class Timer(Thread):
    def __init__(self, interval, function, args=None, kwargs=None):
        super().__init__()
        self.interval, self.function = interval, function
        self.args, self.kwargs = args or [], kwargs or {}
        self.finished = Event()

    def cancel(self):
        self.finished.set()

    @pausing
    def run(self):
        if not (yield from pause(self.interval, self.finished.is_set)):
            yield from tasks.go(self.function, *self.args, **self.kwargs)
        self.finished.set()


class Event:
    def __init__(self):
        self._set = False

    def is_set(self):
        return self._set

    isSet = is_set

    def set(self):
        self._set = True

    def clear(self):
        self._set = False

    @pausing
    def wait(self, timeout=None):
        return (yield from pause(timeout, self.is_set))


class Lock:
    """Also those that count or that one thread can take again."""

    def __init__(self, free=1):
        self._free = free

    def _can_take(self):
        return self._free > 0

    def _take(self):
        self._free -= 1

    @pausing
    def acquire(self, blocking=True, timeout=-1):
        if not blocking:
            timeout = 0
        elif timeout is not None and timeout < 0:
            timeout = None
        if not self._can_take() and (timeout == 0 or not (yield from pause(timeout, self._can_take))):
            return False
        self._take()
        return True

    def release(self, n=1):
        self._free += n

    def locked(self):
        return not self._can_take()

    def __enter__(self):
        return self.acquire()

    def __exit__(self, *_):
        self.release()


class Simple(Lock):
    def __init__(self):
        super().__init__()

    def release(self):
        if self._free:
            raise RuntimeError("release unlocked lock")
        self._free = 1


class Again(Lock):
    def __init__(self):
        super().__init__()
        self._owner, self._times = None, 0

    def _can_take(self):
        return self._owner in (None, tasks.task)

    def _take(self):
        self._owner = tasks.task
        self._times += 1

    def release(self):
        if self._owner is not tasks.task or not self._times:
            raise RuntimeError("cannot release un-acquired lock")
        self._times -= 1
        if not self._times:
            self._owner = None


class Condition(Lock):
    def __init__(self, lock=None):
        super().__init__()
        self._lock = lock or Again()
        self._waiting = []

    def _can_take(self):
        return self._lock._can_take()

    def _take(self):
        self._lock._take()

    def release(self):
        self._lock.release()

    @pausing
    def wait(self, timeout=None):
        mine = Event()
        self._waiting.append(mine)
        self._lock.release()
        told = yield from pause(timeout, mine.is_set)
        if not told:
            self._waiting.remove(mine)
        yield from pause(None, self._lock._can_take)
        self._lock._take()
        return told

    @pausing
    def wait_for(self, predicate, timeout=None):
        end = None if timeout is None else tasks.world.now() + timeout * 1000
        while not (result := (yield from tasks.go(predicate))):
            left = None if end is None else (end - tasks.world.now()) / 1000
            if left is not None and left <= 0:
                break
            yield from WAITING[Condition.wait](self, left)
        return result

    def notify(self, n=1):
        for waiting in self._waiting[:n]:
            waiting.set()
        del self._waiting[:n]

    def notify_all(self):
        self.notify(len(self._waiting))


class Taken:
    """A lock that `with` has already waited for."""

    def __init__(self, lock):
        self.lock = lock

    def __enter__(self):
        return self.lock if isinstance(self.lock, Condition) else True

    def __exit__(self, *_):
        self.lock.release()


class Local:
    def __init__(self):
        object.__setattr__(self, "_all", {})

    def _own(self):
        return self._all.setdefault(tasks.task, {})

    def __getattr__(self, name):
        try:
            return self._own()[name]
        except KeyError:
            raise AttributeError(name) from None

    def __setattr__(self, name, value):
        self._own()[name] = value

    def __delattr__(self, name):
        del self._own()[name]


main = Thread.__new__(Thread)
main.__dict__.update(name="MainThread", daemon=False, task=None, _number=0)


def current_thread():
    return main if tasks is None or tasks.task is None else tasks.task.thread


def living():
    return [task.thread for task in tasks.all if not task.is_over and isinstance(task.thread, Thread)]


# --- Queues and pools --------------------------------------------------------


def queue_like(kind):
    class Queue(kind):
        @pausing
        def get(self, block=True, timeout=None):
            if not self._qsize() and not (block and (yield from pause(timeout, self._qsize))):
                raise queue.Empty
            return self._get()

        @pausing
        def put(self, item, block=True, timeout=None):
            def has_room():
                return self.maxsize <= 0 or self._qsize() < self.maxsize

            if not has_room() and not (block and (yield from pause(timeout, has_room))):
                raise queue.Full
            self._put(item)
            self.unfinished_tasks += 1

        @pausing
        def join(self):
            yield from pause(None, lambda: not self.unfinished_tasks)

    Queue.__name__ = Queue.__qualname__ = kind.__name__
    return Queue


class Future(concurrent.futures.Future):
    @pausing
    def result(self, timeout=None):
        yield from pause(timeout, self.done)
        return concurrent.futures.Future.result(self, 0)

    @pausing
    def exception(self, timeout=None):
        yield from pause(timeout, self.done)
        return concurrent.futures.Future.exception(self, 0)


class Pool(concurrent.futures.Executor):
    """`ThreadPoolExecutor`."""

    def __init__(self, max_workers=None, thread_name_prefix="", initializer=None, initargs=()):
        self._free = Lock(max_workers or 8)
        self._name = thread_name_prefix or "ThreadPoolExecutor"
        self._waiting = set()
        self._is_shut = False

    def submit(self, fn, /, *args, **kwargs):
        if self._is_shut:
            raise RuntimeError("cannot schedule new futures after shutdown")
        future = Future()

        def steps():
            yield from WAITING[Lock.acquire](self._free)
            try:
                if future.set_running_or_notify_cancel():
                    future.set_result((yield from tasks.go(fn, *args, **kwargs)))
            except BaseException as error:
                future.set_exception(error)
            finally:
                self._free.release()
                self._waiting.discard(future)

        self._waiting.add(future)
        thread = Thread(name=self._name, daemon=False)
        thread.task = tasks.add(steps(), thread)
        return future

    @pausing
    def shutdown(self, wait=True, *, cancel_futures=False):
        self._is_shut = True
        for future in list(self._waiting) if cancel_futures else []:
            future.cancel()
        if wait:
            yield from pause(None, lambda: not self._waiting)


def begin(world, script, module):
    """Runs the script to its end."""
    global tasks
    tasks = Tasks(world)
    tasks.pauses = WAITING
    threading.Thread, threading.Timer, threading.Event = Thread, Timer, Event
    threading.Lock, threading.RLock, threading.Condition = Simple, Again, Condition
    threading.Semaphore = threading.BoundedSemaphore = Lock
    threading.local = Local
    threading.current_thread = threading.currentThread = current_thread
    threading.main_thread = lambda: main
    threading.get_ident = threading.get_native_id = lambda: current_thread()._number
    threading.enumerate = living
    threading.active_count = lambda: len(living())
    queue.Queue = queue.SimpleQueue = queue_like(queue.Queue)
    queue.LifoQueue = queue_like(queue.LifoQueue)
    queue.PriorityQueue = queue_like(queue.PriorityQueue)
    concurrent.futures.ThreadPoolExecutor = Pool
    world.time.sleep = sleep
    tasks.begin(script, module)
