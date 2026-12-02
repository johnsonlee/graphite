package wiring.app;

import org.springframework.stereotype.Component;

@Component
public class CardGateway implements Gateway {
    public boolean charge(int cents) {
        return cents > 0;
    }
}
