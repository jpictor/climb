"""
Website: private S3 bucket + CloudFront (origin access control) at the
environment's domain, with /api/* routed to the HTTP API on the same origin.

Site files are not part of the stack (no BucketDeployment): build and publish
them with app/scripts/publish_web.sh.
"""

from aws_cdk import CfnOutput, Duration, RemovalPolicy, Stack
from aws_cdk import aws_certificatemanager as acm
from aws_cdk import aws_cloudfront as cf
from aws_cdk import aws_cloudfront_origins as origins
from aws_cdk import aws_route53 as route53
from aws_cdk import aws_route53_targets as r53_targets
from aws_cdk import aws_s3 as s3
from constructs import Construct

from .api_stack import ClimbApiStack
from .auth_stack import ClimbAuthStack
from .config import ClimbConfig
from .data_stack import ClimbDataStack

SPA_REWRITE = """
function handler(event) {
  var req = event.request;
  var last = req.uri.split('/').pop();
  if (last.indexOf('.') === -1) { req.uri = '/index.html'; }
  return req;
}
"""


class ClimbWebStack(Stack):
    def __init__(self, scope: Construct, cid: str, *, cfg: ClimbConfig, data: ClimbDataStack,
                 auth: ClimbAuthStack, api: ClimbApiStack, **kwargs):
        super().__init__(scope, cid, description=f"Climb {cfg.env_name}: website and CDN", **kwargs)

        site = s3.Bucket(
            self, "SiteBucket",
            bucket_name=cfg.name("web"),
            block_public_access=s3.BlockPublicAccess.BLOCK_ALL,
            encryption=s3.BucketEncryption.S3_MANAGED,
            enforce_ssl=True,
            object_ownership=s3.ObjectOwnership.BUCKET_OWNER_ENFORCED,
            removal_policy=RemovalPolicy.DESTROY,   # rebuildable build output
            auto_delete_objects=True,
        )

        bucket = data.bucket.bucket_name
        csp = "; ".join([
            "default-src 'self'",
            "script-src 'self'",
            "style-src 'self' 'unsafe-inline'",
            # Map tiles (app/frontend/src/components/TrackMap.tsx): USGS The National Map and OpenTopoMap.
            "img-src 'self' data: https://basemap.nationalmap.gov https://*.tile.opentopomap.org",
            "font-src 'self'",
            f"connect-src 'self' https://cognito-idp.{cfg.region}.amazonaws.com {auth.hosted_ui_url} "
            f"https://{bucket}.s3.{cfg.region}.amazonaws.com https://{bucket}.s3.amazonaws.com",
            f"form-action 'self' {auth.hosted_ui_url}",
            "frame-ancestors 'none'",
            "base-uri 'self'",
            "object-src 'none'",
        ])
        headers = cf.ResponseHeadersPolicy(
            self, "SecurityHeaders",
            response_headers_policy_name=f"climb-{cfg.env_name}-security-headers",
            security_headers_behavior=cf.ResponseSecurityHeadersBehavior(
                content_security_policy=cf.ResponseHeadersContentSecurityPolicy(content_security_policy=csp, override=True),
                content_type_options=cf.ResponseHeadersContentTypeOptions(override=True),
                frame_options=cf.ResponseHeadersFrameOptions(frame_option=cf.HeadersFrameOption.DENY, override=True),
                referrer_policy=cf.ResponseHeadersReferrerPolicy(
                    referrer_policy=cf.HeadersReferrerPolicy.STRICT_ORIGIN_WHEN_CROSS_ORIGIN, override=True),
                strict_transport_security=cf.ResponseHeadersStrictTransportSecurity(
                    access_control_max_age=Duration.days(730), include_subdomains=True, override=True),
            ),
            custom_headers_behavior=cf.ResponseCustomHeadersBehavior(custom_headers=[
                cf.ResponseCustomHeader(header="Permissions-Policy",
                                        value="geolocation=(), camera=(), microphone=()", override=True),
            ]),
        )
        spa = cf.Function(self, "SpaRewrite", code=cf.FunctionCode.from_inline(SPA_REWRITE),
                          runtime=cf.FunctionRuntime.JS_2_0, comment="Serve index.html for app routes")

        cert = acm.Certificate.from_certificate_arn(self, "WildcardCert", cfg.certificate_arn)
        self.distribution = cf.Distribution(
            self, "Distribution",
            comment=f"climb {cfg.env_name}",
            domain_names=[cfg.domain],
            certificate=cert,
            minimum_protocol_version=cf.SecurityPolicyProtocol.TLS_V1_2_2021,
            http_version=cf.HttpVersion.HTTP2_AND_3,
            price_class=cf.PriceClass.PRICE_CLASS_100,
            default_root_object="index.html",
            default_behavior=cf.BehaviorOptions(
                origin=origins.S3BucketOrigin.with_origin_access_control(site),
                viewer_protocol_policy=cf.ViewerProtocolPolicy.REDIRECT_TO_HTTPS,
                cache_policy=cf.CachePolicy.CACHING_OPTIMIZED,
                response_headers_policy=headers,
                function_associations=[cf.FunctionAssociation(function=spa, event_type=cf.FunctionEventType.VIEWER_REQUEST)],
            ),
            additional_behaviors={
                "/api/*": cf.BehaviorOptions(
                    origin=origins.HttpOrigin(api.api_domain, protocol_policy=cf.OriginProtocolPolicy.HTTPS_ONLY),
                    viewer_protocol_policy=cf.ViewerProtocolPolicy.HTTPS_ONLY,
                    allowed_methods=cf.AllowedMethods.ALLOW_ALL,
                    cache_policy=cf.CachePolicy.CACHING_DISABLED,
                    origin_request_policy=cf.OriginRequestPolicy.ALL_VIEWER_EXCEPT_HOST_HEADER,
                    response_headers_policy=headers,
                ),
            },
        )

        zone = route53.HostedZone.from_hosted_zone_attributes(
            self, "Zone", hosted_zone_id=cfg.hosted_zone_id, zone_name=cfg.zone_name)
        target = route53.RecordTarget.from_alias(r53_targets.CloudFrontTarget(self.distribution))
        route53.ARecord(self, "AliasA", zone=zone, record_name=cfg.domain, target=target)
        route53.AaaaRecord(self, "AliasAAAA", zone=zone, record_name=cfg.domain, target=target)

        CfnOutput(self, "SiteUrl", value=cfg.site_origin)
        CfnOutput(self, "SiteBucketName", value=site.bucket_name)
        CfnOutput(self, "DistributionId", value=self.distribution.distribution_id)
