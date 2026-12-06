//! Find the JMAP session host for an email domain without authentication (RFC 8620 §2.2).
use std::collections::HashSet;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Srv {
    pub target: String,
    pub port: u16,
    pub priority: u16,
    pub weight: u16,
}

trait Resolver {
    fn srv(&self, name: &str) -> Vec<Srv>;
}

fn dns_host(name: &str) -> Option<String> {
    let host = idna::domain_to_ascii_strict(name.strip_suffix('.').unwrap_or(name)).ok()?;
    // A numeric final label could be interpreted as an IP address rather than a DNS name.
    let last = host.rsplit('.').next()?;
    if last.is_empty() || last.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let url = reqwest::Url::parse(&format!("https://{host}")).ok()?;
    (url.host_str() == Some(&host)).then_some(host)
}

impl Srv {
    fn authority(&self) -> Option<String> {
        let host = dns_host(&self.target)?;
        match self.port {
            0 => None,
            443 => Some(host),
            port => Some(format!("{host}:{port}")),
        }
    }
}

fn random_below(upper: u64) -> u64 {
    let limit = u64::MAX - u64::MAX % upper;
    loop {
        let mut bytes = [0; 8];
        if getrandom::getrandom(&mut bytes).is_err() { return 0; }
        let value = u64::from_ne_bytes(bytes);
        if value < limit { return value % upper; }
    }
}

fn srv_order(records: Vec<Srv>, mut choose: impl FnMut(u64) -> u64) -> Vec<String> {
    let mut records: Vec<_> = records.into_iter().filter_map(|r| Some((r.priority, r.weight, r.authority()?))).collect();
    records.sort_by_key(|(priority, weight, _)| (*priority, *weight));
    let mut order = Vec::with_capacity(records.len());
    while let Some(&(priority, _, _)) = records.first() {
        let group = &records[..records.partition_point(|r| r.0 == priority)];
        let total: u64 = group.iter().map(|r| u64::from(r.1)).sum();
        let index = if total == 0 {
            choose(group.len() as u64) as usize
        } else {
            // RFC 2782 chooses inclusively from 0 to the sum, with zero weights first.
            let ticket = choose(total + 1);
            let mut sum = 0;
            group.iter().position(|r| { sum += u64::from(r.1); sum >= ticket }).unwrap()
        };
        order.push(records.remove(index).2);
    }
    order
}

fn find<T>(domain: &str, resolver: &impl Resolver, choose: impl FnMut(u64) -> u64, mut probe: impl FnMut(&str) -> Option<T>) -> Option<(String, T)> {
    let domain = dns_host(domain)?;
    let srv = resolver.srv(&format!("_jmap._tcp.{domain}"));
    let fallbacks = [domain.clone(), format!("mail.{domain}"), format!("jmap.{domain}")];
    let mut tried = HashSet::new();
    srv_order(srv, choose).into_iter().chain(fallbacks)
        .filter(|server| tried.insert(server.clone()))
        .find_map(|server| probe(&server).map(|evidence| (server, evidence)))
}

pub fn discover(domain: &str, current: impl Fn() -> bool) -> Option<(String, crate::jmap::ProbeEvidence)> {
    if !current() { return None; }
    find(domain, &SystemResolver, random_below, |server| current().then(|| crate::jmap::probe(server).ok()).flatten())
}

pub fn requires_confirmation(domain: &str, authority: &str, evidence: crate::jmap::ProbeEvidence) -> bool {
    let Some(domain) = dns_host(domain) else { return true };
    let host = authority.split(':').next().unwrap_or_default();
    if host == domain { return false; }
    evidence == crate::jmap::ProbeEvidence::Challenge
        || !host.strip_suffix(&domain).is_some_and(|prefix| prefix.ends_with('.'))
}

struct SystemResolver;

#[cfg(windows)]
mod windows_dns {
    use super::{Resolver, Srv, SystemResolver};
    use windows::core::PCWSTR;
    use windows::Win32::NetworkManagement::Dns::*;

    impl Resolver for SystemResolver {
        fn srv(&self, name: &str) -> Vec<Srv> {
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let mut head = std::ptr::null_mut();
            let opts = DNS_QUERY_TREAT_AS_FQDN | DNS_QUERY_NO_MULTICAST;
            // The W function returns wide records through the API's generic record pointer.
            unsafe {
                let status = DnsQuery_W(PCWSTR(wide.as_ptr()), DNS_TYPE_SRV, opts, None, &mut head, None);
                let records = if status.0 == 0 { read_records(head.cast()) } else { Vec::new() };
                if !head.is_null() { DnsFree(Some(head.cast()), DnsFreeRecordList); }
                records
            }
        }
    }

    // SAFETY: `next` must be null or a live DNS_RECORDW list with valid SRV strings.
    unsafe fn read_records(mut next: *const DNS_RECORDW) -> Vec<Srv> {
        let mut out = Vec::new();
        while let Some(r) = unsafe { next.as_ref() } {
            next = r.pNext;
            let section = unsafe { r.Flags.DW } & 3; // DNS_RECORD_FLAGS.Section (low two bits)
            if r.wType != DNS_TYPE_SRV.0 || section != DnsSectionAnswer.0 as u32 { continue; }
            let srv = unsafe { r.Data.SRV };
            if srv.pNameTarget.is_null() { continue; }
            if let Ok(target) = unsafe { srv.pNameTarget.to_string() } {
                out.push(Srv { target, port: srv.wPort, priority: srv.wPriority, weight: srv.wWeight });
            }
        }
        out
    }

    #[cfg(test)]
    #[test]
    fn reads_wide_srv_answers_only() {
        let mut target: Vec<u16> = "Jmap.Example.COM.".encode_utf16().chain([0]).collect();
        let mut record = DNS_RECORDW::default();
        record.wType = DNS_TYPE_SRV.0;
        record.Flags.DW = DnsSectionAnswer.0 as u32;
        record.Data.SRV = DNS_SRV_DATAW { pNameTarget: windows::core::PWSTR(target.as_mut_ptr()), wPriority: 25, wWeight: 8, wPort: 8443, Pad: 0 };
        let mut additional = record;
        additional.Flags.DW = DnsSectionAddtional.0 as u32;
        record.pNext = &mut additional;
        assert_eq!(unsafe { read_records(&record) }, vec![Srv { target: "Jmap.Example.COM.".into(), port: 8443, priority: 25, weight: 8 }]);
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Resolver for SystemResolver {
    fn srv(&self, name: &str) -> Vec<Srv> { crate::platform::dns::srv(name) }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
impl Resolver for SystemResolver {
    fn srv(&self, _: &str) -> Vec<Srv> { Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeResolver(Vec<Srv>);

    impl Resolver for FakeResolver {
        fn srv(&self, name: &str) -> Vec<Srv> {
            assert_eq!(name, "_jmap._tcp.example.com");
            self.0.iter().map(|r| srv(&r.target, r.port, r.priority, r.weight)).collect()
        }
    }

    fn srv(target: &str, port: u16, priority: u16, weight: u16) -> Srv {
        Srv { target: target.into(), port, priority, weight }
    }

    #[test]
    fn srv_priority_weight_and_port_precede_fallbacks() {
        let resolver = FakeResolver(vec![
            srv("backup.example.com.", 443, 20, 90),
            srv("Zero.Example.COM.", 8443, 10, 0),
            srv("heavy.example.com.", 1443, 10, 50),
            srv("light.example.com.", 443, 10, 2),
            srv(".", 443, 0, 0),
            srv("example.com/path", 443, 0, 0),
            srv("example.com", 0, 0, 0),
        ]);
        let mut draws = [53, 3, 1, 91].into_iter();
        let mut tried = Vec::new();
        let found = find("Example.COM", &resolver, |upper| {
            assert_eq!(draws.next(), Some(upper));
            upper - 1
        }, |host| {
            tried.push(host.to_string());
            (host == "backup.example.com").then_some(())
        });
        assert_eq!(found.as_ref().map(|(host, _)| host.as_str()), Some("backup.example.com"));
        assert_eq!(tried, ["heavy.example.com:1443", "light.example.com", "zero.example.com:8443", "backup.example.com"]);
        assert_eq!(srv_order(vec![srv("zero.example.com", 443, 0, 0), srv("other.example.com", 443, 0, 10)], |_| 0), ["zero.example.com", "other.example.com"]);
    }

    #[test]
    fn falls_back_in_order_and_stops_at_first_pass() {
        // A bare-domain SRV uses the same URL as the first fallback. Try it once.
        for resolver in [FakeResolver(vec![]), FakeResolver(vec![srv("example.com.", 443, 0, 0)])] {
            for (wanted, expected) in [
                (Some("example.com"), &["example.com"][..]),
                (Some("mail.example.com"), &["example.com", "mail.example.com"]),
                (Some("jmap.example.com"), &["example.com", "mail.example.com", "jmap.example.com"]),
                (None, &["example.com", "mail.example.com", "jmap.example.com"]),
            ] {
                let mut tried = Vec::new();
                let found = find("example.com", &resolver, |_| 0, |host| {
                    tried.push(host.to_string());
                    (Some(host) == wanted).then_some(())
                });
                assert_eq!(found.as_ref().map(|(host, _)| host.as_str()), wanted);
                assert_eq!(tried, expected);
            }
        }
    }
}
