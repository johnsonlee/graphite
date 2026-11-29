package wiring.app;

import org.springframework.stereotype.Component;

@Component("bank")
public class BankGateway implements Gateway {
    public boolean charge(int cents) {
        return cents > 100;
    }
}
