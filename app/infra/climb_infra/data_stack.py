"""Storage: private S3 bucket for GPX files and results, DynamoDB table for climbs and settings."""

from aws_cdk import Duration, RemovalPolicy, Stack
from aws_cdk import aws_dynamodb as dynamodb
from aws_cdk import aws_s3 as s3
from constructs import Construct

from .config import ClimbConfig


class ClimbDataStack(Stack):
    def __init__(self, scope: Construct, cid: str, *, cfg: ClimbConfig, **kwargs):
        super().__init__(scope, cid, description=f"Climb {cfg.env_name}: user data storage", **kwargs)
        removal = RemovalPolicy.RETAIN if cfg.retain_data else RemovalPolicy.DESTROY

        # No versioning on purpose: "delete my data" must really delete the files.
        self.bucket = s3.Bucket(
            self, "DataBucket",
            bucket_name=cfg.name("data"),
            block_public_access=s3.BlockPublicAccess.BLOCK_ALL,
            encryption=s3.BucketEncryption.S3_MANAGED,
            enforce_ssl=True,
            object_ownership=s3.ObjectOwnership.BUCKET_OWNER_ENFORCED,
            event_bridge_enabled=True,
            cors=[s3.CorsRule(
                allowed_methods=[s3.HttpMethods.POST],
                allowed_origins=[cfg.site_origin],
                allowed_headers=["*"],
                max_age=3000,
            )],
            lifecycle_rules=[s3.LifecycleRule(abort_incomplete_multipart_upload_after=Duration.days(1))],
            removal_policy=removal,
            auto_delete_objects=not cfg.retain_data,
        )

        self.table = dynamodb.TableV2(
            self, "Table",
            table_name=f"climb-{cfg.env_name}",
            partition_key=dynamodb.Attribute(name="pk", type=dynamodb.AttributeType.STRING),
            sort_key=dynamodb.Attribute(name="sk", type=dynamodb.AttributeType.STRING),
            billing=dynamodb.Billing.on_demand(),
            point_in_time_recovery_specification=dynamodb.PointInTimeRecoverySpecification(
                point_in_time_recovery_enabled=cfg.retain_data),
            deletion_protection=cfg.retain_data,
            removal_policy=removal,
        )
