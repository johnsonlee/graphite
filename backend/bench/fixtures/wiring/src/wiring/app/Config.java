package wiring.app;

import org.springframework.context.annotation.Bean;
import org.springframework.context.annotation.Configuration;

@Configuration
public class Config {
    /** A factory: the bean is the return type, and the parameter is injected. */
    @Bean
    public Mailer mailer(Audit audit) {
        return new Mailer(audit);
    }
}
