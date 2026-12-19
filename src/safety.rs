//! A reboot-only inference interlock. It is NOT a replacement for firmware
//! shutdown, thermal throttling, electrical protection or a machine-check handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault { CpuUnsupported, ThermalAlert, ThermalCritical, Computation, OperatorStop }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guard { fault: Option<Fault> }
impl Guard {
    pub const fn new() -> Self { Self {fault:None} }
    pub fn fault(&self) -> Option<Fault> { self.fault }
    pub fn latch(&mut self, fault: Fault) { if self.fault.is_none() { self.fault = Some(fault); } }
    pub fn allowed(&self) -> bool { self.fault.is_none() }
    pub fn observe_thermal(&mut self, status: u64) {
        if status & (1<<4) != 0 { self.latch(Fault::ThermalCritical); }
        else if status & ((1<<0)|(1<<2)) != 0 { self.latch(Fault::ThermalAlert); }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thermal_and_operator_faults_are_latched() {
        let mut g = Guard::new();
        g.observe_thermal(1<<31); assert!(g.allowed());
        g.observe_thermal(1); assert_eq!(g.fault(),Some(Fault::ThermalAlert));
        g.observe_thermal(0); g.latch(Fault::OperatorStop); assert!(!g.allowed());
        assert_eq!(g.fault(),Some(Fault::ThermalAlert));
        let mut g = Guard::new(); g.observe_thermal(1<<4);
        assert_eq!(g.fault(),Some(Fault::ThermalCritical));
        let mut g = Guard::new(); g.latch(Fault::OperatorStop); assert!(!g.allowed());
    }
}
