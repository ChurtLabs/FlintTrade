# ruff: noqa: E402 (libraries must load before the clock is changed)
"""Runs a script made for OpenAlgo inside FlintTrade's sealed box.

FlintTrade starts this file; the script itself comes as the first answer.
Here are a clock that shows the time of the test, and a stand-in for the
`openalgo` package. Every price and order goes through `ask`, to
crates/script/src/market.rs, which has the candles and keeps the account.

What this file can't do truthfully it doesn't do at all: `stop` ends the
test and gives the reason. It must not raise, because scripts often catch
every error and carry on.
"""

import collections
import datetime as real
import functools
import json
import os
import sys
import time
import types

import _host

IST = real.timezone(real.timedelta(hours=5, minutes=30), "IST")
EPOCH = real.datetime(1970, 1, 1, tzinfo=real.UTC)
DAY = 86_400_000


def leave(code):
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.flush()
        except Exception:
            pass
    os._exit(code)


def ask(what, /, **details):
    try:
        answer = _host.call(json.dumps({"ask": what, **details}).encode())
    except Exception:
        # The test is over: FlintTrade has kept the reason.
        leave(3)
    return json.loads(answer)


def stop(why):
    ask("stop", why=why)
    leave(3)


def note(what):
    ask("note", what=what)


# --- The candles and the clock ---------------------------------------------

start = ask("start")
SYMBOL, EXCHANGE, MINUTES = start["symbol"], start["exchange"], start["minutes"]
SIZE = MINUTES * 60_000


class Seen:
    """What the script may know at this moment."""

    finished = []  # [opening time, open, high, low, close, volume]
    opened = 0  # when the current candle opened
    price = 0.0  # its opening price
    clock = 0.0  # milliseconds since 1970
    asked = set()  # what was asked for since the candle opened or an order
    is_repeating = False
    waits = collections.Counter()  # where, knowing what, it waited for news


def take(answer):
    if answer.get("over"):
        leave(0)
    Seen.finished.extend([row[0], *map(float, row[1:])] for row in answer["past"])
    Seen.opened, price = answer["now"]
    Seen.price = float(price)
    Seen.clock = max(Seen.clock, Seen.opened)
    Seen.asked = set()
    Seen.is_repeating = False


take(start)


def looked(*what):
    """Notes that the script asked for this price again and learnt nothing."""
    Seen.is_repeating = Seen.is_repeating or what in Seen.asked
    Seen.asked.add(what)


def acted():
    Seen.asked = set()
    Seen.is_repeating = False


def sleep(seconds):
    seconds = float(seconds)
    if seconds < 0:
        raise ValueError("sleep length must be non-negative")
    Seen.clock += seconds * 1000
    # A script that has asked the same twice and done nothing waits for news,
    # and there is none before the next candle. Once that has happened at the
    # same line a few times, the second round is spared.
    here = sys._getframe(1)
    place = (here.f_code, here.f_lineno, frozenset(Seen.asked))
    if Seen.is_repeating:
        Seen.waits[place] += 1
    if Seen.is_repeating or Seen.waits[place] >= 3:
        Seen.clock = max(Seen.clock, Seen.opened + SIZE)
    if Seen.clock >= Seen.opened + SIZE:
        take(ask("next", until=int(Seen.clock)))


def moment(zone=IST):
    return (EPOCH + real.timedelta(milliseconds=Seen.clock)).astimezone(zone)


gmtime, strftime, asctime = time.gmtime, time.strftime, time.asctime


class Clock:
    """`logging` keeps `time.localtime` in a class, where a plain function
    would turn into a method. The real one doesn't, and nor does this."""

    def __init__(self, ahead):
        self.ahead = ahead

    def __call__(self, seconds=None):
        seconds = Seen.clock / 1000 if seconds is None else seconds
        return gmtime(seconds + self.ahead)


localtime = Clock(19_800)


time.sleep = sleep
time.time = lambda: Seen.clock / 1000
time.time_ns = lambda: int(Seen.clock * 1_000_000)
time.monotonic = time.perf_counter = time.time
time.monotonic_ns = time.perf_counter_ns = time.time_ns
time.localtime = localtime
time.gmtime = Clock(0)
time.strftime = lambda form, at=None: strftime(form, localtime() if at is None else at)
time.asctime = lambda at=None: asctime(localtime() if at is None else at)
time.ctime = lambda seconds=None: asctime(localtime(seconds))


class Kind(type):
    """Lets dates made elsewhere count as dates here."""

    def __instancecheck__(cls, value):
        return isinstance(value, cls.__mro__[1])

    def __subclasscheck__(cls, other):
        return issubclass(other, cls.__mro__[1])


class date(real.date, metaclass=Kind):
    @classmethod
    def today(cls):
        now = moment()
        return cls(now.year, now.month, now.day)


class datetime(real.datetime, metaclass=Kind):
    @classmethod
    def now(cls, tz=None):
        return cls.fromtimestamp(Seen.clock / 1000, tz)

    @classmethod
    def today(cls):
        return cls.now()

    @classmethod
    def utcnow(cls):
        return cls.now(real.UTC).replace(tzinfo=None)

    @classmethod
    def fromtimestamp(cls, seconds, tz=None):
        if tz is not None:
            return super().fromtimestamp(seconds, tz)
        return super().fromtimestamp(seconds, IST).replace(tzinfo=None)


# Libraries load with Python's own dates; only the script gets these.
import numpy
import pandas

real_date, real_datetime = real.date, real.datetime
pandas.Timestamp.now = classmethod(lambda cls, tz=None: cls(datetime.now(tz)))
pandas.Timestamp.today = classmethod(lambda cls, tz=None: cls(datetime.now(tz)))
pandas.Timestamp.utcnow = classmethod(lambda cls: cls(datetime.now(real.UTC)))
real.date, real.datetime = date, datetime


# --- What a test can't have ------------------------------------------------

import socket
import subprocess
import threading


def not_possible(why):
    return lambda *_, **__: stop(why)


threading.Thread.start = not_possible("The script does several things at once (threads). A test can only follow one.")
socket.socket = socket.create_connection = socket.getaddrinfo = not_possible(
    "The script uses the internet by itself. Imported scripts have no internet."
)
subprocess.Popen.__init__ = not_possible("The script starts another program. Imported scripts can't.")


# --- Candles in other sizes ------------------------------------------------


class Built:
    """Finished candles put together into larger ones, as they come."""

    def __init__(self, minutes):
        self.minutes = minutes
        self.rows = []
        self.day = None
        self.first = 0  # when the current day's first candle opened
        self.used = 0

    def begins(self, opened):
        """When the larger candle that holds this moment began."""
        day = (opened + 19_800_000) // DAY
        if day != self.day:
            self.day, self.first = day, opened
        size = self.minutes * 60_000
        if self.minutes >= 1440:
            return day * DAY - 19_800_000
        return self.first + (opened - self.first) // size * size

    def add(self, rows, opened, first, high, low, close, volume):
        begins = self.begins(opened)
        if rows and rows[-1][0] == begins:
            last = rows[-1]
            last[2] = max(last[2], high)
            last[3] = min(last[3], low)
            last[4] = close
            last[5] += volume
        else:
            rows.append([begins, first, high, low, close, volume])

    def all(self):
        """Every candle, with the current one as far as it is known."""
        for row in Seen.finished[self.used :]:
            self.add(self.rows, *row)
        self.used = len(Seen.finished)
        price = Seen.price
        rows = [*self.rows[:-1], *(list(row) for row in self.rows[-1:])]
        self.add(rows, Seen.opened, price, price, price, price, 0.0)
        return rows


built = {}
WORDS = {f"{m}m": m for m in (1, 2, 3, 5, 10, 15, 20, 30)}
WORDS |= {f"{h}h": h * 60 for h in (1, 2, 3, 4)} | {"D": 1440}


def candles(interval):
    minutes = WORDS.get(interval)
    if minutes is None:
        stop(f"The script asks for candles of the size {interval}, which a test can't give.")
    if minutes < MINUTES or (minutes % MINUTES and minutes != 1440):
        stop(f"The script asks for {interval} candles. Test it on candles of that size or smaller.")
    if minutes not in built:
        built[minutes] = Built(minutes)
    return built[minutes].all()


def millis(day):
    year, month, date = map(int, str(day)[:10].split("-"))
    return int(real_datetime(year, month, date, tzinfo=IST).timestamp() * 1000)


# --- The stand-in for openalgo ---------------------------------------------


def refusal(message):
    return {
        "status": "error",
        "message": message,
        "code": 400,
        "error_type": "api_error",
    }


def text(value):
    return "0" if value is None or value == "" else str(value)


def when(millis):
    at = (EPOCH + real.timedelta(milliseconds=millis)).astimezone(IST)
    return at.strftime("%d-%b-%Y %H:%M:%S")


class Api:
    """`openalgo.api`, as in version 2.4.1 of the package."""

    def __init__(
        self,
        api_key,
        host="http://127.0.0.1:5000",
        version="v1",
        timeout=120.0,
        ws_port=None,
        ws_url=None,
        verbose=False,
        auto_reconnect=True,
    ):
        self.api_key, self.host, self.version = api_key, host, version
        self._product = "MIS"

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        stop(f"The script uses OpenAlgo's {name}, which a test can't answer yet.")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False

    def close(self):
        pass

    def _check(self, symbol, exchange):
        if (symbol, exchange) != (SYMBOL, EXCHANGE):
            stop(f"The script asks for {symbol} on {exchange}. This test has the candles of {SYMBOL} on {EXCHANGE}.")

    # Prices

    def history(self, *, symbol, exchange, interval, start_date, end_date, source="api", **_):
        self._check(symbol, exchange)
        try:
            first, last = millis(start_date), millis(end_date) + DAY
        except ValueError:
            return refusal("The dates must look like 2026-12-31")
        looked("history", interval, first, last)
        rows = candles(interval)
        if rows[0][0] >= first + 7 * DAY:
            note(
                f"The script asked for prices from {str(start_date)[:10]}."
                " The test's candles start later, so its first signals may differ."
            )
        rows = [row for row in rows if first <= row[0] < last]
        if not rows:
            return {
                "status": "error",
                "message": "No data available for the specified period",
                "error_type": "no_data",
            }
        opened, first, high, low, close, volume = zip(*rows)
        if interval == "D":
            index = pandas.to_datetime([at + 19_800_000 for at in opened], unit="ms")
        else:
            index = pandas.to_datetime(opened, unit="ms", utc=True)
            index = index.tz_convert("Asia/Kolkata")
        return pandas.DataFrame(
            {
                "close": close,
                "high": high,
                "low": low,
                "open": first,
                "volume": numpy.array(volume, dtype="int64"),
            },
            index=index.rename("timestamp"),
        )

    def quotes(self, *, symbol, exchange, **_):
        self._check(symbol, exchange)
        looked("quotes")
        days = candles("D")
        today = days[-1]
        return {
            "status": "success",
            "data": {
                "ask": Seen.price,
                "bid": Seen.price,
                "high": today[2],
                "low": today[3],
                "ltp": Seen.price,
                "oi": 0,
                "open": today[1],
                "prev_close": days[-2][4] if len(days) > 1 else 0,
                "volume": int(today[5]),
            },
        }

    def intervals(self, **_):
        can = [w for w, m in WORDS.items() if m >= MINUTES and m % MINUTES == 0]
        return {
            "status": "success",
            "data": {
                "seconds": [],
                "minutes": [w for w in can if w.endswith("m")],
                "hours": [w for w in can if w.endswith("h")],
                "days": ["D"],
                "weeks": [],
                "months": [],
            },
        }

    # Orders

    def _order(self, symbol, exchange, action, kind, product, quantity, extra, change=None):
        self._check(symbol, exchange)
        for name in ("target", "stoploss", "trailing_sl"):
            if text(extra.get(name)).strip("0.") != "":
                stop(f"The script sends an order with a {name}, which a test can't follow yet.")
        acted()
        details = {
            "action": str(action).upper(),
            "kind": str(kind).upper(),
            "quantity": str(quantity),
            "price": text(extra.get("price")),
            "trigger": text(extra.get("trigger_price")),
        }
        if change is not None:
            answer = ask("change", order=change, **details)
        else:
            answer = ask("place", product=str(product).upper(), **details)
        if "refused" in answer:
            return refusal(answer["refused"])
        self._product = str(product).upper()
        return {"orderid": str(answer["order"]), "status": "success"}

    def _units(self):
        return int(ask("position")["units"])

    def placeorder(
        self,
        *,
        strategy="Python",
        symbol,
        action,
        exchange,
        price_type="MARKET",
        product="MIS",
        quantity=1,
        **extra,
    ):
        return self._order(symbol, exchange, action, price_type, product, quantity, extra)

    def placesmartorder(
        self,
        *,
        strategy="Python",
        symbol,
        action,
        exchange,
        price_type="MARKET",
        product="MIS",
        quantity=1,
        position_size,
        **extra,
    ):
        self._check(symbol, exchange)
        try:
            wanted = int(float(position_size))
        except ValueError:
            return refusal("The position size is not a number")
        held = self._units()
        if wanted == held and (wanted != 0 or text(quantity) == "0"):
            acted()
            return {
                "status": "success",
                "message": "Positions Already Matched. No Action needed.",
            }
        if wanted != held:
            action = "BUY" if wanted > held else "SELL"
            quantity = abs(wanted - held)
        return self._order(symbol, exchange, action, price_type, product, quantity, extra)

    def basketorder(self, *, strategy="Python", orders, **_):
        results = []
        for order in orders:
            order = dict(order)
            answer = self._order(
                order.pop("symbol"),
                order.pop("exchange"),
                order.pop("action"),
                order.pop("pricetype", order.pop("price_type", "MARKET")),
                order.pop("product", "MIS"),
                order.pop("quantity"),
                order,
            )
            results.append({**answer, "symbol": SYMBOL})
        return {"results": results, "status": "success"}

    def splitorder(
        self,
        *,
        strategy="Python",
        symbol,
        action,
        exchange,
        quantity,
        splitsize,
        price_type="MARKET",
        product="MIS",
        **extra,
    ):
        left, size, results = int(quantity), int(splitsize), []
        if size <= 0 or left <= 0 or left > size * 100:
            return refusal("The split must give 1 to 100 orders")
        while left > 0:
            units = min(left, size)
            answer = self._order(symbol, exchange, action, price_type, product, units, extra)
            results.append({"order_num": len(results) + 1, "quantity": units, **answer})
            left -= units
        return {
            "results": results,
            "split_size": size,
            "status": "success",
            "total_quantity": int(quantity),
        }

    def modifyorder(
        self,
        *,
        order_id,
        strategy="Python",
        symbol,
        action,
        exchange,
        price_type="LIMIT",
        product,
        quantity,
        price,
        disclosed_quantity="0",
        trigger_price="0",
        **extra,
    ):
        extra |= {"price": price, "trigger_price": trigger_price}
        number = self._number(order_id)
        return self._order(symbol, exchange, action, price_type, product, quantity, extra, number)

    @staticmethod
    def _number(order_id):
        return int(order_id) if str(order_id).isdecimal() else 0

    def cancelorder(self, *, order_id, strategy="Python", **_):
        acted()
        if not ask("cancel", order=self._number(order_id))["done"]:
            return refusal("The order no longer waits")
        return {"orderid": str(order_id), "status": "success"}

    def cancelallorder(self, *, strategy="Python", **_):
        acted()
        waiting = [
            order["order"] for order in ask("orders")["orders"] if order["status"] in ("open", "trigger pending")
        ]
        for order in waiting:
            ask("cancel", order=order)
        return {
            "canceled_orders": [str(order) for order in waiting],
            "failed_cancellations": [],
            "message": f"Canceled {len(waiting)} orders. Failed to cancel 0 orders.",
            "status": "success",
        }

    def closeposition(self, *, strategy="Python", **_):
        held = self._units()
        if held:
            side = "SELL" if held > 0 else "BUY"
            self._order(SYMBOL, EXCHANGE, side, "MARKET", self._product, abs(held), {})
        return {"message": "All Open Positions Squared Off", "status": "success"}

    # The account

    def _shown(self, order):
        return {
            "action": order["action"],
            "average_price": float(order["average"]),
            "exchange": EXCHANGE,
            "order_status": order["status"],
            "orderid": str(order["order"]),
            "price": float(order["price"]),
            "pricetype": order["kind"],
            "product": self._product,
            "quantity": order["units"],
            "symbol": SYMBOL,
            "timestamp": when(order["time"]),
            "trigger_price": float(order["trigger"]),
        }

    def orderstatus(self, *, order_id, strategy="Python", **_):
        for order in ask("orders")["orders"]:
            if str(order["order"]) == str(order_id):
                return {"data": self._shown(order), "status": "success"}
        return refusal("Order not found")

    def orderbook(self, **_):
        orders = [self._shown(order) for order in ask("orders")["orders"]]

        def count(name, *values):
            return sum(order[name] in values for order in orders)

        return {
            "data": {
                "orders": orders,
                "statistics": {
                    "total_buy_orders": count("action", "BUY"),
                    "total_completed_orders": count("order_status", "complete"),
                    "total_open_orders": count("order_status", "open", "trigger pending"),
                    "total_rejected_orders": 0,
                    "total_sell_orders": count("action", "SELL"),
                },
            },
            "status": "success",
        }

    def tradebook(self, **_):
        trades = []
        for order in self.orderbook()["data"]["orders"]:
            if order["order_status"] == "complete":
                value = order["average_price"] * int(order["quantity"])
                trades.append({**order, "trade_value": value})
        return {"data": trades, "status": "success"}

    def openposition(self, *, strategy="Python", symbol, exchange, product, **_):
        self._check(symbol, exchange)
        held = self._units() if str(product).upper() == self._product else 0
        return {"quantity": str(held), "status": "success"}

    def positionbook(self, **_):
        position = ask("position")
        held = []
        if position["units"] != "0":
            held.append(
                {
                    "average_price": position["average"],
                    "exchange": EXCHANGE,
                    "ltp": Seen.price,
                    "product": self._product,
                    "quantity": position["units"],
                    "symbol": SYMBOL,
                }
            )
        return {"data": held, "status": "success"}

    def analyzerstatus(self, **_):
        return {
            "data": {"analyze_mode": True, "mode": "analyze", "total_logs": 0},
            "status": "success",
        }

    def _message(self, **_):
        note("The script sends messages. They were not sent.")
        return {"message": "Notification sent successfully", "status": "success"}

    telegram = whatsapp = discord = slack = _message


def guarded(name, call):
    """A fault of this file must end the test: the script might swallow it."""

    @functools.wraps(call)
    def answer(*args, **options):
        try:
            return call(*args, **options)
        except Exception as error:
            # One step deep, the script itself called with wrong arguments.
            if error.__traceback__.tb_next is None:
                raise
            stop(f"OpenAlgo's {name} went wrong in the test: {error!r}")

    return answer


for name, call in list(vars(Api).items()):
    if isinstance(call, types.FunctionType) and not name.startswith("_"):
        setattr(Api, name, guarded(name, call))

openalgo = types.ModuleType("openalgo")
openalgo.api = Api
openalgo.__version__ = "2.4.1"
openalgo.__path__ = []


def missing(name):
    if name.startswith("__"):
        raise AttributeError(name)
    stop(f"The script uses OpenAlgo's {name}, which a test can't give yet.")


openalgo.__getattr__ = missing
sys.modules["openalgo"] = openalgo

dotenv = types.ModuleType("dotenv")
dotenv.load_dotenv = lambda *_, **__: False
dotenv.find_dotenv = lambda *_, **__: ""
sys.modules["dotenv"] = dotenv
os.environ["OPENALGO_API_KEY"] = "test"
os.environ["HOST_SERVER"] = "http://127.0.0.1:5000"


# --- The script ------------------------------------------------------------


def run(script):
    module = types.ModuleType("__main__")
    module.__file__ = "strategy.py"
    sys.modules["__main__"] = module
    sys.argv = ["strategy.py"]
    try:
        exec(compile(script, "strategy.py", "exec"), module.__dict__)
    except SystemExit as end:
        leave(0 if end.code in (None, 0) else 1)
    except ModuleNotFoundError as error:
        if str(error.name).partition(".")[0] == "openalgo":
            stop(f"The script uses {error.name}, which a test can't give yet.")
        stop(f"The script needs the Python library {error.name}, which is not here.")
    except BaseException as error:
        import traceback

        traceback.print_exception(error)
        leave(1)
    leave(0)


run(start["script"])
