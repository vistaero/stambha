# A live log show may include records past --end. Enforce [lo, hi) on
# compact-format timestamps, rejecting headers and continuation lines.
lo != "" || hi != "" {
    stamp=substr($0,1,19)
    if (stamp !~ /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9] [0-9][0-9]:[0-9][0-9]:[0-9][0-9]$/ || stamp < lo || stamp >= hi) next
}
# Aggregate ordered observations only. Adjacent messages may be from different clients.
# No raw input, account identifiers, URLs or response contents are printed.
# phase 1 is an HTTP 200 response, phase 2 adds a successful Start.
/ADIGetIDMSRouting failed! Error: -45061([ .,]|$)/ {
    routes++
    pending++
    next
}
/Start provisioning response code: / {
    if (phase) gaps++
    phase=0
    if (pending==2) pairs++
    if (/Start provisioning response code: 200([ .,]|$)/) {
        ok++
        routed+=(pending!=0)
        phase=1
    } else if (/Start provisioning response code: 503([ .,]|$)/) {
        busy++
        blocked+=(pending!=0)
    } else other++
    pending=0
    next
}
/ADIProvisioningStart succeeded/ {
    starts++
    if (phase==1) phase=2
    else {
        gaps++
        phase=0
    }
    next
}
/ADIProvisioningEnd (failed|succeeded)/ {
    if (phase!=2) gaps++
    if (/ADIProvisioningEnd failed[.] Error: -43004([ .,]|$)/) {
        failures++
        if (phase==2) triples++
    } else if (/ADIProvisioningEnd succeeded/) success++
    else other++
    phase=0
}
END {
    if (phase) gaps++
    print "routing",routes+0,"http200",ok+0,"http503",busy+0,"afterRouting",routed+0,blocked+0
    print "twoRoutesBeforeResponse",pairs+0,"trailingRoutes",pending+0
    print "starts",starts+0,"end43004",failures+0,"endOK",success+0,"triples",triples+0,"gaps",gaps+0,"other",other+0
}
