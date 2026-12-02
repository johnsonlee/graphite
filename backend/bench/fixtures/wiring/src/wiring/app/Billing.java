package wiring.app;

import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.stereotype.Service;

@Service
public class Billing {
    /** Two gateways and nothing to choose by. */
    @Autowired
    Gateway gateway;

    public boolean pay(int cents) {
        return gateway.charge(cents);
    }
}
