package wiring.app;

/** A bean by the application stereotype it carries. */
@UseCase
public class Checkout {
    private final Billing billing;

    public Checkout(Billing billing) {
        this.billing = billing;
    }

    public boolean run(int cents) {
        return billing.pay(cents);
    }
}
