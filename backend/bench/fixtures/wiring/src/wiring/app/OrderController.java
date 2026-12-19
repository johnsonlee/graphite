package wiring.app;

import org.springframework.web.bind.annotation.GetMapping;

public class OrderController {
    @GetMapping("/status") public void status() {}

    @GetMapping("/orders") public void handle(int id) {}
    public void handle(String name) {}

    @GetMapping("/by-id") public void lookup(int id) {}
    @GetMapping("/by-name") public void lookup(String name) {}
}
