PORTNAME= pfSense-pkg-irminsul
PORTVERSION= 0.2.4
CATEGORIES= net
MAINTAINER= konkers@konkers.net
COMMENT= Genshin Impact GOOD exporter for pfSense
WWW= https://github.com/RafaelDiasCampos/irminsul-pfsense

LICENSE= MIT
LICENSE_FILE= ${WRKSRC}/LICENSE

.if defined(IRMS_LOCAL_SOURCE)
MASTER_SITES=
DISTFILES=
WRKSRC= ${IRMS_LOCAL_SOURCE}
.else
USE_GITHUB= yes
GH_ACCOUNT= RafaelDiasCampos
GH_PROJECT= irminsul-pfsense
GH_TAGNAME= v${PORTVERSION}
.endif

USES= cargo ssl
CARGO_FEATURES= --no-default-features pfsense
CARGO_BUILD_ARGS+= --bin irminsul-pfsense
CARGO_ENV+= IRMS_DATA_OFFLINE=1
CARGO_USE_GITHUB= yes

SUB_FILES= pkg-install pkg-deinstall
SUB_LIST= PORTNAME=${PORTNAME}

LIB_DEPENDS= libpcap.so:net/libpcap

do-install:
	${MKDIR} ${STAGEDIR}${PREFIX}/sbin
	${MKDIR} ${STAGEDIR}${PREFIX}/etc/rc.d
	${MKDIR} ${STAGEDIR}${PREFIX}/pkg
	${MKDIR} ${STAGEDIR}${DATADIR}
	${MKDIR} ${STAGEDIR}${PREFIX}/www/packages/irminsul
	${INSTALL_PROGRAM} ${CARGO_TARGET_DIR}/release/irminsul-pfsense \
		${STAGEDIR}${PREFIX}/sbin/irminsul-pfsense
	${INSTALL_SCRIPT} ${FILESDIR}/usr/local/sbin/irminsul-update \
		${STAGEDIR}${PREFIX}/sbin/irminsul-update
	${INSTALL_SCRIPT} ${FILESDIR}/usr/local/etc/rc.d/irminsul \
		${STAGEDIR}${PREFIX}/etc/rc.d/irminsul
	${INSTALL_DATA} ${FILESDIR}/usr/local/pkg/irminsul.xml \
		${STAGEDIR}${PREFIX}/pkg/irminsul.xml
	${INSTALL_DATA} ${FILESDIR}/usr/local/share/pfSense-pkg-irminsul/info.xml \
		${STAGEDIR}${PREFIX}/share/pfSense-pkg-irminsul/info.xml
	${INSTALL_DATA} ${FILESDIR}/usr/local/www/packages/irminsul/index.php \
		${STAGEDIR}${PREFIX}/www/packages/irminsul/index.php
	${REINPLACE_CMD} -i '' -e 's|%%PKGVERSION%%|${PKGVERSION}|' \
		${STAGEDIR}${PREFIX}/share/pfSense-pkg-irminsul/info.xml \
		${STAGEDIR}${PREFIX}/pkg/irminsul.xml

.include <bsd.port.mk>
