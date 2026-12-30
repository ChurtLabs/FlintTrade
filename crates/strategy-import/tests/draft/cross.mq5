//+------------------------------------------------------------------+
//| Moving average cross                                             |
//+------------------------------------------------------------------+
#include <Trade\Trade.mqh>
input int    FastPeriod = 9;
input int    SlowPeriod = 21;
input double Lots       = 1.0;
input string ApiKey     = "9f8b2c7d41e6a0535c1e";
CTrade trade;
int fast, slow;

int OnInit()
{
   fast = iMA(_Symbol, _Period, FastPeriod, 0, MODE_EMA, PRICE_CLOSE);
   slow = iMA(_Symbol, _Period, SlowPeriod, 0, MODE_EMA, PRICE_CLOSE);
   return INIT_SUCCEEDED;
}

void OnTick()
{
   double f[], s[];
   CopyBuffer(fast, 0, 1, 2, f);
   CopyBuffer(slow, 0, 1, 2, s);
   if (f[0] <= s[0] && f[1] > s[1] && !PositionSelect(_Symbol))
      trade.Buy(Lots, _Symbol);
   if (f[0] >= s[0] && f[1] < s[1] && PositionSelect(_Symbol))
      trade.PositionClose(_Symbol);
   Comment("fast ", f[1]);
}
