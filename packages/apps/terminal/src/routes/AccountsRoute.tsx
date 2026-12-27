/**
 * FROZEN: this screen takes fixes only. Its account list and rate limits
 * moved to the native desk's Settings > Brokers (apps/desk).
 * See docs/desk-brokers.md.
 */
import { Page, PageBody, PageHeader } from "@/components/layout/Page";
import { AccountStatusPanel } from "@/components/account/AccountStatusPanel";
import { BrokerRateLimitsPanel } from "@/components/account/BrokerRateLimitsPanel";

export default function AccountsRoute() {
  return (
    <Page>
      <PageHeader title="Accounts" />
      <PageBody>
        <div className="space-y-4">
          <AccountStatusPanel />
          <BrokerRateLimitsPanel />
        </div>
      </PageBody>
    </Page>
  );
}
